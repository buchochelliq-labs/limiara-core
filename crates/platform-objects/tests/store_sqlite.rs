//! The object engine conformance suite on SQLite (ADR 0013, ADR 0015). Runs
//! in ordinary `cargo test`: each workspace gets its own temporary file.

mod conformance;

use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OfferedWhen,
    OBJECTS_MANAGE_PERMISSION,
};
use platform_storage::sqlite::SqliteTenantDatabases;
use std::sync::Arc;

#[test]
fn sqlite_store_passes_the_object_engine_conformance_suite() {
    conformance::on_large_stack(object_engine_suite);
}

async fn object_engine_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let report = conformance::run(store, uuid::Uuid::now_v7(), uuid::Uuid::now_v7()).await;

    assert_ne!(
        databases.path_for(report.tenant_a),
        databases.path_for(report.tenant_b),
        "each workspace lives in its own file"
    );
    let pool = databases.pool(report.tenant_a).await.expect("pool");
    for table in ["audit_log", "outbox"] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&pool)
            .await
            .expect(table);
        assert_eq!(
            count, report.mutations_in_a,
            "{table} holds one row per mutation"
        );
    }
    let foreign: i64 = sqlx::query_scalar("SELECT count(*) FROM records WHERE tenant_id <> ?1")
        .bind(report.tenant_a.to_string())
        .fetch_one(&pool)
        .await
        .expect("foreign rows");
    assert_eq!(foreign, 0);
}

#[tokio::test]
async fn sqlite_store_passes_the_query_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::query::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_path_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::paths::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_calendar_fields_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::calendar_fields::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_device_pins_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::device_pins::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_arrival_prompts_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::arrival_prompts::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_progress_activities_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::progress_activities::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_reminders_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::reminders::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_record_places_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::record_places::run(store, uuid::Uuid::now_v7()).await;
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
        conformance::job_customer::run(store, uuid::Uuid::now_v7()).await;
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
    conformance::device_pins::run_cap(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_installs_contacts_objects_dormant() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::contacts::run(store, uuid::Uuid::now_v7()).await;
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
        let report = conformance::field_service::run(store.clone(), tenant).await;
        conformance::field_service::on_my_way_reads_well(store.clone(), uuid::Uuid::now_v7()).await;
        conformance::field_service::replica_keeps_visit_actions(store, tenant).await;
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

/// 0074 makes `quick_actions` again, to let an update action ask for no
/// fields: the actions a workspace file already holds keep every value, the
/// message 0073 added included, and do not confirm. It runs after 0073, so a
/// file that already took 0073 loses nothing.
#[tokio::test]
async fn sqlite_0074_keeps_the_quick_actions_a_file_already_holds() {
    let directory = tempfile::tempdir().expect("temp dir");
    let before = SQLITE_MIGRATIONS
        .iter()
        .position(|migration| migration.id == "0074_quick_actions_presets_only")
        .expect("0068");
    let tenant = uuid::Uuid::now_v7();
    let earlier = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        &SQLITE_MIGRATIONS[..before],
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(earlier.clone()));
    let admin = ObjectService::new(
        store,
        ObjectCaller::new(
            tenant,
            uuid::Uuid::now_v7(),
            [OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
            Vec::new(),
        ),
    );
    let object = admin
        .create_object(
            serde_json::from_value(serde_json::json!({
                "name": "deal", "label": "Deal", "plural_label": "Deals",
            }))
            .expect("object"),
            MutationContext::new(uuid::Uuid::now_v7()),
        )
        .await
        .expect("an object");
    let pool = earlier.pool(tenant).await.expect("pool");
    let now = chrono::Utc::now().to_rfc3339();
    for (id, name, fields, presets, offered, owner) in [
        (
            uuid::Uuid::now_v7(),
            "rename",
            r#"["name"]"#,
            "{}",
            None,
            None,
        ),
        (
            uuid::Uuid::now_v7(),
            "close",
            r#"["name"]"#,
            r#"{"name":"Closed"}"#,
            Some(r#"{"field":"name","values":["x"]}"#),
            Some("example.plugin"),
        ),
    ] {
        sqlx::query(
            "INSERT INTO quick_actions (tenant_id, id, object_id, name, label, kind, position, \
             fields, presets, version, created_at, updated_at, offered_when, owner_plugin, \
             message) \
             VALUES (?1, ?2, ?3, ?4, ?4, 'update', 0, ?5, ?6, 3, ?7, ?7, ?8, ?9, ?10)",
        )
        .bind(tenant.to_string())
        .bind(id.to_string())
        .bind(object.id.to_string())
        .bind(name)
        .bind(fields)
        .bind(presets)
        .bind(&now)
        .bind(offered)
        .bind(owner)
        // A file that already took main's messages (0073) keeps them.
        .bind(owner.map(|_| r#"{"to":["phone"],"defaults":{"en":"On the way"},"body":"Coming"}"#))
        .execute(&pool)
        .await
        .expect("an action in the earlier file");
    }
    drop(pool);
    earlier.close_all().await;

    let current = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(current.clone()));
    let admin = ObjectService::new(
        store,
        ObjectCaller::new(
            tenant,
            uuid::Uuid::now_v7(),
            [OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
            Vec::new(),
        ),
    );
    let actions = admin.quick_actions("custom:deal").await.expect("actions");
    let kept: Vec<_> = actions
        .iter()
        .map(|action| {
            (
                action.name.as_str(),
                action.fields.clone(),
                action.presets.clone(),
                action.offered_when.clone(),
                action.owner_plugin.clone(),
                action.version,
                action.confirm,
            )
        })
        .collect();
    let close = actions
        .iter()
        .find(|action| action.name == "close")
        .expect("close");
    assert_eq!(
        close.message,
        Some(platform_objects::ActionMessage {
            to: vec!["phone".into()],
            names: Vec::new(),
            defaults: [("en".to_owned(), "On the way".to_owned())].into(),
            body: Some("Coming".into()),
        }),
        "the rebuilt table keeps each action's message"
    );
    assert_eq!(
        kept,
        [
            (
                "close",
                vec!["name".to_owned()],
                [("name".to_owned(), serde_json::json!("Closed"))].into(),
                Some(OfferedWhen {
                    field: "name".into(),
                    values: vec!["x".into()],
                }),
                Some("example.plugin".to_owned()),
                3,
                false,
            ),
            (
                "rename",
                vec!["name".to_owned()],
                Default::default(),
                None,
                None,
                3,
                false,
            ),
        ]
    );
    current.close_all().await;
}

#[tokio::test]
async fn sqlite_store_resolves_apps_for_each_member() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::apps::run(store.clone(), uuid::Uuid::now_v7()).await;
    conformance::apps::several_plugins(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_resolves_guided_creates_for_each_member() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::guided_creates::run(store, uuid::Uuid::now_v7()).await;
}

#[test]
fn sqlite_store_keeps_workspace_cards() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::app_cards::run(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_keeps_each_members_dashboard_layout() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = uuid::Uuid::now_v7();
        let changes = conformance::dashboard_layouts::run(store, tenant).await;
        // Each kept or reset arrangement left one audit entry and one event,
        // naming the app and counts only.
        let pool = databases.pool(tenant).await.expect("pool");
        let audited: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE action IN ('apps.layout.saved', 'apps.layout.reset') \
             AND target = 'app:example.today:today'",
        )
        .fetch_one(&pool)
        .await
        .expect("audit");
        assert_eq!(audited, changes);
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE event_type IN \
             ('platform.objects.dashboard-layout-saved.v1', 'platform.objects.dashboard-layout-reset.v1')",
        )
        .fetch_one(&pool)
        .await
        .expect("events");
        assert_eq!(events, changes);
    });
}

#[test]
fn sqlite_store_answers_dashboard_cards_for_each_member() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::dashboard_cards::run(store, uuid::Uuid::now_v7()).await;
    });
}

#[tokio::test]
async fn sqlite_store_installs_the_sales_plugin() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::sales::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_field_type_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::field_types::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_name_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::names::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_numbered_name_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::numbered_names::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_numbers_names_made_on_a_device() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::numbered_names::pushed_offline(&store).await;
}

#[tokio::test]
async fn sqlite_store_imports_records_with_their_identity() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::import::run(store, tenant).await;

    let pool = databases.pool(tenant).await.expect("pool");
    // One audit entry per committed batch, naming every record.
    let batches: Vec<String> = sqlx::query_scalar(
        "SELECT metadata FROM audit_log WHERE action = 'objects.records.imported' ORDER BY occurred_at",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    assert_eq!(
        batches.len(),
        4,
        "organisations, two of people and the ticket"
    );
    let named: Vec<String> = batches
        .iter()
        .flat_map(|metadata| {
            let metadata: serde_json::Value = serde_json::from_str(metadata).expect("json");
            metadata["records"]
                .as_array()
                .expect("records")
                .iter()
                .filter_map(|id| id.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(named, report.imported);
    // No event of its own for any imported record.
    for record in &report.imported {
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE json_extract(envelope, '$.payload.entity_id') = ?1",
        )
        .bind(record)
        .fetch_one(&pool)
        .await
        .expect("events");
        assert_eq!(events, 0, "{record}");
    }
}

#[tokio::test]
async fn sqlite_store_adds_extension_fields_to_host_objects() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::extension_fields::run(store, uuid::Uuid::now_v7(), uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_keeps_addresses() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    conformance::addresses::run(store, tenant).await;

    // Events, audit and the change log name the address field, never its
    // parts or coordinates, nor what a formula over it reads (ADR 0041;
    // ADR 0015 §5; ADR 0038). History and the search index may hold them.
    let pool = databases.pool(tenant).await.expect("pool");
    let named: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox \
         WHERE event_type = 'platform.objects.record-updated.v1' \
         AND EXISTS (SELECT 1 FROM json_each(envelope, '$.payload.changed_fields') \
                     WHERE value = 'custom:home')",
    )
    .fetch_one(&pool)
    .await
    .expect("events");
    assert!(named >= 2, "updates name the field");
    for query in [
        "SELECT envelope FROM outbox",
        "SELECT action || ' ' || target || ' ' || metadata FROM audit_log",
        "SELECT kind || ' ' || fields FROM record_changes",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(query)
            .fetch_all(&pool)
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
async fn sqlite_replica_keeps_addresses() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::addresses::replica(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_keeps_text_lists() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::text_lists::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_lets_a_role_customise_one_object() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::customise::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_keeps_field_governance() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::governance::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_offers_optional_dependency_objects() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::optional_dependencies::run(store, uuid::Uuid::now_v7(), uuid::Uuid::now_v7())
        .await;
}

#[tokio::test]
async fn sqlite_store_pushes_composed_names_from_a_device() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::names::pushed_offline(&store).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_search_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::search::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_validation_rule_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::rules::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_draft_settings_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let changes = conformance::draft_settings::run(store, tenant).await;

    // Each change left one event and one audit entry naming the days.
    let pool = databases.pool(tenant).await.expect("pool");
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE event_type = 'platform.objects.draft-settings-updated.v1'",
    )
    .fetch_all(&pool)
    .await
    .expect("events");
    assert_eq!(i64::try_from(events.len()).expect("count"), changes);
    assert!(events
        .iter()
        .all(|envelope| envelope.contains("\"expiry_days\"")));
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.draft_settings.updated'",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert_eq!(audited, changes);
}

#[tokio::test]
async fn sqlite_store_passes_the_workspace_settings_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let changes = conformance::workspace_settings::run(store, tenant).await;

    // Each change left one event and one audit entry naming the zone.
    let pool = databases.pool(tenant).await.expect("pool");
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE event_type = 'platform.objects.workspace-settings-updated.v1'",
    )
    .fetch_all(&pool)
    .await
    .expect("events");
    assert_eq!(i64::try_from(events.len()).expect("count"), changes);
    assert!(events
        .iter()
        .all(|envelope| envelope.contains("\"previous_time_zone\"")
            && envelope.contains("\"previous_address_lookup\"")
            && envelope.contains("\"previous_contacts_export_ios\"")));
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.workspace_settings.updated'",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert_eq!(audited, changes);
    // Allow Add to Contacts turned on and off again (ADR 0052 §2), each
    // audited with the value before.
    let turned: Vec<(bool, bool)> = sqlx::query_as(
        "SELECT json_extract(metadata, '$.previous_contacts_export_ios'), \
         json_extract(metadata, '$.contacts_export_ios') FROM audit_log \
         WHERE action = 'objects.workspace_settings.updated' \
         AND json_extract(metadata, '$.previous_contacts_export_ios') \
         <> json_extract(metadata, '$.contacts_export_ios') \
         ORDER BY occurred_at, id",
    )
    .fetch_all(&pool)
    .await
    .expect("audited changes");
    assert_eq!(
        turned,
        [(false, true), (true, false), (false, true), (true, false)]
    );
}

/// The template's changes are audited and published without its text.
#[tokio::test]
async fn sqlite_store_prepares_action_messages() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    conformance::action_messages::run(store, tenant).await;

    let pool = databases.pool(tenant).await.expect("pool");
    let audited: Vec<(String,)> = sqlx::query_as(
        "SELECT metadata FROM audit_log WHERE action = 'objects.quick_action.message_changed'",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    assert!(audited.len() >= 4, "{}", audited.len());
    assert!(audited
        .iter()
        .any(|(metadata,)| metadata.contains("\"custom\":true")));
    assert!(audited
        .iter()
        .any(|(metadata,)| metadata.contains("\"custom\":false")));
    let events: Vec<(String,)> = sqlx::query_as(
        "SELECT envelope FROM outbox \
         WHERE event_type = 'platform.objects.quick-action-message-changed.v1'",
    )
    .fetch_all(&pool)
    .await
    .expect("events");
    assert_eq!(events.len(), audited.len());
    // Each entry says why, and proves which text went and came by digest
    // and length; an upgrade that dropped the workspace's text left one.
    use sha2::Digest as _;
    let digest = |text: &str| -> String {
        sha2::Sha256::digest(text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    let dropped = format!(
        "{} {{{{record.client.example.loyalty:nickname}}}}",
        conformance::action_messages::UPGRADE_MARK
    );
    let upgrade: Vec<serde_json::Value> = audited
        .iter()
        .map(|(metadata,)| serde_json::from_str(metadata).expect("json"))
        .filter(|entry: &serde_json::Value| entry["reason"] == "upgrade")
        .collect();
    assert_eq!(upgrade.len(), 1, "{audited:?}");
    assert_eq!(upgrade[0]["before"]["sha256"], digest(&dropped));
    assert_eq!(upgrade[0]["before"]["length"], dropped.chars().count());
    assert_eq!(upgrade[0]["after"], serde_json::Value::Null);
    assert_eq!(upgrade[0]["custom"], false);
    for reason in ["edited", "reset"] {
        assert!(audited
            .iter()
            .any(|(metadata,)| metadata.contains(&format!("\"reason\":\"{reason}\""))));
    }
    // The event says why, and carries no digest.
    assert!(events
        .iter()
        .all(|(envelope,)| envelope.contains("\"reason\"") && !envelope.contains("sha256")));
    // Neither holds the template, and nothing anywhere says a message was
    // prepared or sent.
    let mark = conformance::action_messages::TEMPLATE_MARK;
    let everything: Vec<(String,)> =
        sqlx::query_as("SELECT metadata FROM audit_log UNION ALL SELECT envelope FROM outbox")
            .fetch_all(&pool)
            .await
            .expect("evidence");
    assert!(everything.iter().all(|(text,)| !text.contains(mark)
        && !text.contains(conformance::action_messages::UPGRADE_MARK)));
    assert!(everything
        .iter()
        .all(|(text,)| !text.contains("message.sent") && !text.contains("message.prepared")));
}

#[tokio::test]
async fn sqlite_store_passes_the_quick_action_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    conformance::quick_actions::run(store, tenant).await;

    // Every change left its event; none carries a preset value.
    let pool = databases.pool(tenant).await.expect("pool");
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT event_type, envelope FROM outbox WHERE event_type LIKE 'platform.objects.quick-action-%'",
    )
    .fetch_all(&pool)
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
        "SELECT count(*) FROM audit_log WHERE action LIKE 'objects.quick_action.%'",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert_eq!(audited, i64::try_from(rows.len()).expect("count"));
}

#[tokio::test]
async fn sqlite_store_passes_the_formula_field_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::formulas::run(store, uuid::Uuid::now_v7()).await;
}

#[test]
fn sqlite_store_passes_the_automation_conformance_suite() {
    conformance::on_large_stack(automation_suite);
}

/// Saves nest through automations, which in debug builds takes more stack
/// than a test thread's.
async fn automation_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::automations::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_previous_lookup_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::previous_lookups::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_record_filter_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::record_filters::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_composed_text_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::composed_text::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_automation_job_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::jobs::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_composite_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::composite::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_bulk_job_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::bulk::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_relationship_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::relationships::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_rollup_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::rollups::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_report_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::reports::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sqlite_store_keeps_the_report_limit() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::reports::limit(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_hierarchy_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::hierarchy::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_extensible_picklist_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::extensible::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_shown_for_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::shown_for::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_related_list_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::related::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_related_to_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::related_to::run(store, tenant).await;

    // The events of records holding related-to values name what changed,
    // never the values (ADR 0015 §5).
    let pool = databases.pool(tenant).await.expect("pool");
    let envelopes: Vec<String> = sqlx::query_scalar("SELECT envelope FROM outbox")
        .fetch_all(&pool)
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
}

#[tokio::test]
async fn sqlite_store_keeps_related_to_fields_in_a_replica() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::related_to::replica(store).await;
}

#[tokio::test]
async fn sqlite_store_keeps_quick_actions_in_a_replica() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::quick_action_replicas::run(store).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_sync_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::sync::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_replica_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::replica::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_client_id_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::client_ids::run(store, uuid::Uuid::now_v7()).await;
}

#[test]
fn sqlite_store_passes_the_push_conformance_suite() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::push::run(store).await;
    });
}

#[tokio::test]
async fn sqlite_replica_forgets_change_values_with_their_record_and_change() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::change_values::run(store).await;
}

#[tokio::test]
async fn a_replica_made_before_step_pushes_takes_definitions_again_once() {
    // The migration that keeps each change's values (ADR 0041 §8) makes a
    // replica take the server's definitions again at its next sync, so it
    // drops before-save automations the server no longer serves to devices.
    let index = SQLITE_MIGRATIONS
        .iter()
        .position(|migration| migration.id == "0071_replica_change_values")
        .expect("migration");
    let directory = tempfile::tempdir().expect("temp dir");
    let tenant = uuid::Uuid::now_v7();
    let taken = platform_objects::SyncPositions {
        pushed: 3,
        pulled: Some(40),
        metadata_version: Some(7),
    };
    {
        let before = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            &SQLITE_MIGRATIONS[..index],
        ));
        let store = SqliteObjectStore::new(before.clone());
        let mut tx = store.begin(tenant).await.expect("tx");
        tx.set_sync_positions(taken).await.expect("positions");
        tx.commit().await.expect("commit");
        before.close_all().await;
    }
    let after = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store = SqliteObjectStore::new(after.clone());
    let mut tx = store.begin(tenant).await.expect("tx");
    let positions = tx.sync_positions().await.expect("positions");
    assert_eq!(
        positions,
        platform_objects::SyncPositions {
            metadata_version: None,
            ..taken
        },
        "the definitions are taken again; the positions stay"
    );
    tx.set_sync_positions(taken).await.expect("positions");
    tx.commit().await.expect("commit");
    after.close_all().await;
    // Once only.
    let again = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store = SqliteObjectStore::new(again);
    let mut tx = store.begin(tenant).await.expect("tx");
    assert_eq!(tx.sync_positions().await.expect("positions"), taken);
    tx.commit().await.expect("commit");
}

#[test]
fn sqlite_store_passes_the_conflict_conformance_suite() {
    conformance::on_large_stack(conflict_suite);
}

/// Settling nests saves, which in debug builds takes more stack than a
/// test thread's.
async fn conflict_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::conflicts::run(store).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_replica_definitions_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::definitions::run(store).await;
}

#[test]
fn sqlite_store_tells_once_of_a_restore_overtaken_by_deleting_for_good() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::definitions::overtaken_restores(store).await;
    });
}

#[tokio::test]
async fn sqlite_store_passes_the_replica_lease_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::lease::run(store).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_plugin_object_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::plugin_objects::run(store, tenant).await;

    let pool = databases.pool(tenant).await.expect("pool");
    // The installation's evidence names the plugin that made each change.
    let by_plugin: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.object.created' \
         AND json_extract(metadata, '$.plugin') = 'example.tracker'",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert_eq!(by_plugin, 2);
    let suspensions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.object.suspended' \
         AND json_extract(metadata, '$.plugin') = 'example.tracker'",
    )
    .fetch_one(&pool)
    .await
    .expect("suspensions");
    assert_eq!(suspensions, 4, "two objects, suspended twice");
    // Waking a dormant object (ADR 0035 G11) is audited once, naming its plugin.
    let woken: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.object.woken' \
         AND json_extract(metadata, '$.plugin') = 'example.vault'",
    )
    .fetch_one(&pool)
    .await
    .expect("woken");
    assert_eq!(woken, 2, "one dormant object, woken twice");
    let slept: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.object.slept' \
         AND json_extract(metadata, '$.plugin') = 'example.vault'",
    )
    .fetch_one(&pool)
    .await
    .expect("slept");
    assert_eq!(slept, 1, "put back to sleep once");
    for id in report.record_ids {
        let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM records WHERE id = ?1")
            .bind(id.to_string())
            .fetch_one(&pool)
            .await
            .expect("record");
        assert_eq!(kept, 1);
    }
}

#[tokio::test]
async fn sqlite_store_passes_the_related_action_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::related_actions::run(store, tenant).await;

    let pool = databases.pool(tenant).await.expect("pool");
    // Each skipped related action is audited once, with its reason.
    let skipped: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'objects.quick_action.skipped' \
         AND json_extract(metadata, '$.plugin') = 'platform.activities' \
         AND json_extract(metadata, '$.reason') IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert_eq!(skipped, report.skipped);
    let declared: i64 = sqlx::query_scalar("SELECT count(*) FROM related_actions")
        .fetch_one(&pool)
        .await
        .expect("related actions");
    assert_eq!(
        declared, 3,
        "log_a_call and the upgrades' log_an_email and log_a_meeting"
    );
}

#[tokio::test]
async fn sqlite_store_passes_the_timeline_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    conformance::timeline::run(store, tenant).await;

    let pool = databases.pool(tenant).await.expect("pool");
    // The upgrade dropped Event's declaration; Task's is kept.
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM timeline_sources")
        .fetch_one(&pool)
        .await
        .expect("timeline sources");
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn sqlite_store_passes_the_change_source_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::sources::run(store.clone(), tenant).await;

    // Each creation's audit entry carries the source whole; its event
    // names only the kind.
    let pool = databases.pool(tenant).await.expect("pool");
    for (record, source) in &report.created {
        let metadata: String = sqlx::query_scalar(
            "SELECT metadata FROM audit_log WHERE action = 'records.record.created' AND target = ?1",
        )
        .bind(format!("record:{record}"))
        .fetch_one(&pool)
        .await
        .expect("audit");
        let metadata: serde_json::Value = serde_json::from_str(&metadata).expect("metadata");
        assert_eq!(
            metadata.get("source").unwrap_or(&serde_json::Value::Null),
            source,
            "{record}"
        );
        let envelope: String = sqlx::query_scalar(
            "SELECT envelope FROM outbox WHERE event_type = 'platform.objects.record-created.v1' \
             AND json_extract(envelope, '$.payload.entity_id') = ?1",
        )
        .bind(record)
        .fetch_one(&pool)
        .await
        .expect("event");
        let envelope: serde_json::Value = serde_json::from_str(&envelope).expect("envelope");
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

    // A device's replica records its own changes as the device's.
    let replica = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        replica.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::sources::replica(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_assistant_policy_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::assistant_policy::run(store.clone(), tenant).await;
    conformance::assistant_policy::run_plugin_objects(store, uuid::Uuid::now_v7()).await;

    // Every policy change left its event and audit entry, by API names.
    let pool = databases.pool(tenant).await.expect("pool");
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox WHERE event_type = 'platform.objects.assistant-policy-updated.v1'",
    )
    .fetch_one(&pool)
    .await
    .expect("events");
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action IN \
         ('objects.assistant_settings.updated', 'objects.assistant_policy.updated')",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert!(events >= 6, "{events}");
    assert_eq!(events, audited);

    // The assistant's write names the assistant as its source, and the
    // device that pushed it in the audit entry only.
    let metadata: String = sqlx::query_scalar(
        "SELECT metadata FROM audit_log WHERE action = 'records.record.created' AND target = ?1",
    )
    .bind(format!("record:{}", report.assistant_record))
    .fetch_one(&pool)
    .await
    .expect("audit");
    let metadata: serde_json::Value = serde_json::from_str(&metadata).expect("metadata");
    assert_eq!(
        metadata["source"],
        serde_json::json!({"kind": "assistant", "detail": "siri"})
    );
    assert_eq!(metadata["device_id"], report.device.to_string());
    let envelope: String = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE event_type = 'platform.objects.record-created.v1' \
         AND json_extract(envelope, '$.payload.entity_id') = ?1",
    )
    .bind(&report.assistant_record)
    .fetch_one(&pool)
    .await
    .expect("event");
    assert!(envelope.contains("\"source\":\"assistant\""));
    assert!(!envelope.contains(&report.device.to_string()));
}

#[tokio::test]
async fn sqlite_store_keeps_the_assistant_policy_in_a_replica() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::assistant_policy_replicas::run(store).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_activity_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::activity::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_plugin_settings_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::plugin_settings::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_archive_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::archive::run(store.clone(), tenant).await;

    // Each archive and unarchive left its event, with the source's kind and
    // the standard record payload, and its audit entry.
    let pool = databases.pool(tenant).await.expect("pool");
    for (kind, records) in [
        ("archived", &report.archived),
        ("unarchived", &report.unarchived),
    ] {
        let envelopes: Vec<String> =
            sqlx::query_scalar("SELECT envelope FROM outbox WHERE event_type = ?1 ORDER BY rowid")
                .bind(format!("platform.objects.record-{kind}.v1"))
                .fetch_all(&pool)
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
                .map(|text| serde_json::from_str::<serde_json::Value>(text).expect("envelope"))
                .find(|envelope| envelope["payload"]["entity_id"] == *record)
                .expect("event for the record");
            assert_eq!(envelope["payload"]["source"], "web");
            assert_eq!(envelope["payload"]["changed_fields"], serde_json::json!([]));
            assert!(envelope["payload"]["version"].is_i64());
            let audited: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM audit_log WHERE action = ?1 AND target = ?2",
            )
            .bind(format!("records.record.{kind}"))
            .bind(format!("record:{record}"))
            .fetch_one(&pool)
            .await
            .expect("audit");
            assert!(audited >= 1, "{kind} {record}");
        }
    }

    // A device replica takes the server's archive state.
    let server = tempfile::tempdir().expect("temp dir");
    let device = tempfile::tempdir().expect("temp dir");
    let open = |path: &std::path::Path| -> Arc<dyn ObjectStore> {
        Arc::new(SqliteObjectStore::new(Arc::new(
            SqliteTenantDatabases::new(path, SQLITE_MIGRATIONS),
        )))
    };
    conformance::archive::replica(open(server.path()), open(device.path())).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_field_permission_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::field_permissions::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_keeps_field_permissions_in_a_replica() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::field_permissions::replica(store).await;
}

#[tokio::test]
async fn sqlite_store_keeps_what_a_turned_off_plugin_hides_in_the_bin() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::recycle_bin::turned_off_plugins(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_keeps_details_of_what_a_turned_off_plugin_hides() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::recycle_bin::details_of_turned_off_plugins(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_recycle_bin_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let report = conformance::recycle_bin::run(store, tenant).await;

    // Nothing of a purged record is left: no row in any table naming it.
    let pool = databases.pool(tenant).await.expect("pool");
    for id in &report.purged {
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
            let left: i64 =
                sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE {column} = ?1"))
                    .bind(id.to_string())
                    .fetch_one(&pool)
                    .await
                    .expect(table);
            assert_eq!(left, 0, "{table}.{column} for {id}");
        }
    }
    let survivor: i64 = sqlx::query_scalar("SELECT count(*) FROM records WHERE id = ?1")
        .bind(report.survivor.to_string())
        .fetch_one(&pool)
        .await
        .expect("survivor");
    assert_eq!(survivor, 1);

    // One event per purged record, and one audit entry per batch; the
    // record's earlier evidence stays.
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE event_type = 'platform.objects.record-purged.v1'",
    )
    .fetch_all(&pool)
    .await
    .expect("events");
    let purged_events: Vec<serde_json::Value> = events
        .iter()
        .map(|text| serde_json::from_str(text).expect("envelope"))
        .collect();
    for public_id in &report.purged_public {
        let event = purged_events
            .iter()
            .find(|event| event["payload"]["entity_id"] == *public_id.as_str())
            .unwrap_or_else(|| panic!("event for {public_id}"));
        assert_eq!(event["payload"]["source"], "system");
        assert!(event["payload"]["deleted_at"].is_string());
    }
    let batches: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'records.recycle_bin.purged'",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert!(batches >= i64::from(report.batches), "{batches}");
    let deleted_evidence: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'records.record.deleted'",
    )
    .fetch_one(&pool)
    .await
    .expect("audit");
    assert!(deleted_evidence >= report.purged.len() as i64);
}

#[tokio::test]
async fn sqlite_store_keeps_read_only_fields_and_imported_fields() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::read_only::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_catches_up_imported_records() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::catch_up::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_field_rules_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::field_rules::run(store, uuid::Uuid::now_v7()).await;
}

#[tokio::test]
async fn sqlite_store_passes_the_phone_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::phones::run(store, uuid::Uuid::now_v7()).await;
}

#[test]
fn sqlite_store_keeps_each_members_own_widgets() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = uuid::Uuid::now_v7();
        let changes = conformance::personal_widgets::run(store, tenant).await;
        // Each change left one audit entry naming the app, never the
        // widget's name or query.
        let pool = databases.pool(tenant).await.expect("pool");
        let audited: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE action IN \
             ('apps.widget.created', 'apps.widget.updated', 'apps.widget.deleted') \
             AND target = 'app:example.today:today'",
        )
        .fetch_one(&pool)
        .await
        .expect("audit");
        assert_eq!(audited, changes);
        let leaked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE action LIKE 'apps.widget.%' \
             AND (metadata LIKE '%My visits%' OR metadata LIKE '%SELECT%')",
        )
        .fetch_one(&pool)
        .await
        .expect("details");
        assert_eq!(leaked, 0, "audit entries name no widget's name or query");
    });
}

#[tokio::test]
async fn sqlite_store_passes_the_notes_conformance_suite() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
    conformance::notes::run(store.clone(), uuid::Uuid::now_v7()).await;
    conformance::notes::replica(store).await;
}

#[tokio::test]
async fn sqlite_store_audits_saves_to_device_contacts_without_values() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let (record, actor) = conformance::device_exports::run(store, tenant).await;

    let pool = databases.pool(tenant).await.expect("pool");
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT target, actor_id, metadata FROM audit_log \
         WHERE action = 'records.record.exported_to_device_contacts'",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    let rows: Vec<(String, String, serde_json::Value)> = rows
        .into_iter()
        .map(|(target, actor_id, metadata)| {
            (
                target,
                actor_id,
                serde_json::from_str(&metadata).expect("metadata"),
            )
        })
        .collect();
    conformance::device_exports::check_audit(&rows, &record, actor);
}

/// More held records than one batch looks at are passed over, and the free
/// ones after them go.
#[tokio::test]
async fn sqlite_store_purges_past_thousands_of_held_records() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let mut big = conformance::big_bin::BigBin::new(&store, tenant).await;
    let pool = databases.pool(tenant).await.expect("pool");
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('records')")
        .fetch_all(&pool)
        .await
        .expect("columns");
    for statement in big.copies(&columns, "", 100, 5_500, true) {
        sqlx::query(&statement)
            .execute(&pool)
            .await
            .expect("copies");
    }
    conformance::big_bin::purges_only_what_is_free(store, tenant, 5_503).await;
}

#[test]
fn sqlite_store_lists_the_one_recycle_bin_by_each_sharing_rule() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::sharing(store, uuid::Uuid::now_v7(), uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_lists_details_of_deleted_masters() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::details(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_keeps_who_deleted_a_record() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::deleter(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_pages_through_records_deleted_at_one_moment() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::ties(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_names_who_deleted_imported_records() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::import::deleters(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_gives_details_of_hidden_masters_a_row() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::hidden_masters(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_answers_bin_cursors_by_what_the_caller_sees_now() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::cursors(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_lists_nothing_of_a_turned_off_plugin() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::one_bin::turned_off(store, uuid::Uuid::now_v7()).await;
    });
}

/// A workspace file from before the deleter was kept: the migration names
/// who made each record's latest deletion, and nobody when no entry says.
#[tokio::test]
async fn sqlite_upgrade_names_who_deleted_what_is_in_the_bin() {
    let directory = tempfile::tempdir().expect("temp dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = uuid::Uuid::now_v7();
    let before = conformance::one_bin::before_upgrade(&store, tenant).await;
    let pool = databases.pool(tenant).await.expect("pool");
    for record in &before.unknown {
        for (table, condition) in [
            (
                "record_history",
                "record_id = ?1 AND kind = 'deleted' AND changed_by = ?2",
            ),
            (
                "audit_log",
                "target = (SELECT 'record:' || public_id FROM records WHERE id = ?1) \
                 AND action = 'records.record.deleted' AND actor_id = ?2",
            ),
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE {condition}"))
                .bind(record.id.to_string())
                .bind(before.second.to_string())
                .execute(&pool)
                .await
                .expect(table);
        }
    }
    // Back to the file as it was, then the migration itself, on one
    // connection: another would still hold the schema it read before.
    let mut file = pool.acquire().await.expect("connection");
    let migration = SQLITE_MIGRATIONS
        .iter()
        .find(|migration| migration.id.starts_with("0080_"))
        .expect("0080");
    let indexes: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'index' AND name LIKE 'records_bin_%'",
    )
    .fetch_all(&mut *file)
    .await
    .expect("indexes");
    assert_eq!(indexes.len(), 5, "{indexes:?}");
    for index in indexes {
        sqlx::query(&format!("DROP INDEX {index}"))
            .execute(&mut *file)
            .await
            .expect("index");
    }
    sqlx::query("ALTER TABLE records DROP COLUMN deleted_by")
        .execute(&mut *file)
        .await
        .expect("column");
    sqlx::raw_sql(migration.sql)
        .execute(&mut *file)
        .await
        .expect("migration");
    drop(file);
    conformance::one_bin::after_upgrade(&store, tenant, &before).await;
}

/// The evidence of deleting for good (ADR 0056 §5): one audit entry for each
/// transaction, with the member and the records' ids and no name, and one
/// event for each record.
async fn check_bin_evidence(
    databases: &SqliteTenantDatabases,
    tenant: uuid::Uuid,
    report: &conformance::bin_removal::Evidence,
) {
    let pool = databases.pool(tenant).await.expect("pool");
    let audits: Vec<(Option<String>, String)> = sqlx::query_as(
        "SELECT actor_id, metadata FROM audit_log \
         WHERE action = 'records.recycle_bin.deleted_for_good'",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE event_type = 'platform.objects.record-purged.v1'",
    )
    .fetch_all(&pool)
    .await
    .expect("events");
    conformance::bin_removal::check_evidence(
        report,
        audits
            .iter()
            .map(|(actor, metadata)| {
                (
                    actor.as_deref().and_then(|id| id.parse().ok()),
                    serde_json::from_str(metadata).expect("metadata"),
                )
            })
            .collect(),
        events
            .iter()
            .map(|event| serde_json::from_str(event).expect("event"))
            .collect(),
    );
}

#[test]
fn sqlite_store_only_a_person_who_may_change_every_record_deletes_for_good() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal::who_may(store, uuid::Uuid::now_v7(), uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_deletes_for_good_what_the_member_was_shown() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = uuid::Uuid::now_v7();
        let report = conformance::bin_removal::deleting(store, tenant).await;
        check_bin_evidence(&databases, tenant, &report).await;
    });
}

#[test]
fn sqlite_store_lets_a_restore_and_a_deletion_for_good_race() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal::races(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_empties_the_bin_of_what_was_counted() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = uuid::Uuid::now_v7();
        let report = conformance::bin_removal::emptying(store, tenant).await;
        check_bin_evidence(&databases, tenant, &report).await;
    });
}

#[test]
fn sqlite_store_keeps_what_a_turned_off_plugin_ties_when_emptying() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal::staying(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_counts_a_detail_of_an_unshown_master_when_emptying() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal::unshown_master(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_takes_no_chosen_detail_that_stays_when_deleting_for_good() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal_meanwhile::chosen_details(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_empties_the_bin_of_nothing_that_was_not_counted() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal_meanwhile::others(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_keeps_a_master_with_a_detail_that_stays_when_emptying() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal_meanwhile::details_that_stay(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_keeps_what_was_deleted_again_from_deleting_for_good() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases));
        conformance::bin_removal_meanwhile::deleted_again(store, uuid::Uuid::now_v7()).await;
    });
}

#[test]
fn sqlite_store_passes_the_translations_conformance_suite() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = uuid::Uuid::now_v7();
        let changes = conformance::translations::run(store, tenant, uuid::Uuid::now_v7()).await;
        let pool = databases.pool(tenant).await.expect("pool");
        for query in [
            "SELECT count(*) FROM audit_log WHERE action = 'objects.translations.updated'",
            "SELECT count(*) FROM outbox \
             WHERE event_type = 'platform.objects.translations-updated.v1'",
        ] {
            let count: i64 = sqlx::query_scalar(query)
                .fetch_one(&pool)
                .await
                .expect("count");
            assert_eq!(count, changes, "{query}");
        }
    });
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
                        conformance::who_and_where::$rule(store, uuid::Uuid::now_v7()).await;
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
