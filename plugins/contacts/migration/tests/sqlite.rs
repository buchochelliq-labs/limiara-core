//! The migration between the SQLite Contacts and engine stores.

mod conformance;

use contacts_plugin::store::{ContactsStore, SqliteContactsStore};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::ObjectStore;
use platform_storage::sqlite::SqliteTenantDatabases;
use std::sync::Arc;

#[test]
fn a_sqlite_workspace_cuts_over_to_the_engine() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let store: Arc<dyn ContactsStore> = Arc::new(SqliteContactsStore::new(Arc::new(
            SqliteTenantDatabases::new(
                directory.path().join("contacts"),
                contacts_plugin::store::sqlite::SQLITE_MIGRATIONS,
            ),
        )));
        let objects: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(Arc::new(
            SqliteTenantDatabases::new(
                directory.path().join("engine"),
                platform_objects::store::sqlite::SQLITE_MIGRATIONS,
            ),
        )));
        // No worker projects activity on SQLite, so the cutover waits for
        // none.
        conformance::cutover(store, objects, uuid::Uuid::now_v7(), None).await;
    });
}

#[test]
fn a_sqlite_workspace_rolls_back_after_cutover() {
    conformance::on_large_stack(|| async {
        let directory = tempfile::tempdir().expect("temp dir");
        let files = Arc::new(SqliteTenantDatabases::new(
            directory.path().join("contacts"),
            contacts_plugin::store::sqlite::SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ContactsStore> = Arc::new(SqliteContactsStore::new(files.clone()));
        let objects: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(Arc::new(
            SqliteTenantDatabases::new(
                directory.path().join("engine"),
                platform_objects::store::sqlite::SQLITE_MIGRATIONS,
            ),
        )));
        let audits: conformance::Audits = Arc::new(move |tenant, action| {
            let files = files.clone();
            Box::pin(async move {
                let pool = files.pool(tenant).await.expect("workspace file");
                let rows: Vec<(Option<String>, String)> = sqlx::query_as(
                    "SELECT actor_id, metadata FROM audit_log \
                     WHERE tenant_id = ?1 AND action = ?2 ORDER BY occurred_at",
                )
                .bind(tenant.to_string())
                .bind(action)
                .fetch_all(&pool)
                .await
                .expect("audit");
                rows.into_iter()
                    .map(|(actor, metadata)| {
                        (
                            actor.map(|actor| actor.parse().expect("actor id")),
                            serde_json::from_str(&metadata).expect("metadata"),
                        )
                    })
                    .collect()
            })
        });
        conformance::rollback(store, objects, uuid::Uuid::now_v7(), None, audits).await;
    });
}

#[test]
fn a_sqlite_workspace_moves_to_the_engine() {
    conformance::on_large_stack(sqlite_workspace);
}

async fn sqlite_workspace() {
    let directory = tempfile::tempdir().expect("temp dir");
    let contacts = Arc::new(SqliteTenantDatabases::new(
        directory.path().join("contacts"),
        contacts_plugin::store::sqlite::SQLITE_MIGRATIONS,
    ));
    let engine = Arc::new(SqliteTenantDatabases::new(
        directory.path().join("engine"),
        platform_objects::store::sqlite::SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ContactsStore> = Arc::new(SqliteContactsStore::new(contacts.clone()));
    let objects: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(engine));
    let write_activity: conformance::WriteActivity = Arc::new(
        move |tenant, entity_type, public_id, version, occurred_at| {
            let contacts = contacts.clone();
            Box::pin(async move {
                let pool = contacts.pool(tenant).await.expect("pool");
                sqlx::query(
                    "INSERT INTO p_contacts_activity (tenant_id, event_id, entity_type, \
                       entity_public_id, action, entity_version, actor_id, occurred_at) \
                     VALUES (?1, ?2, ?3, ?4, 'updated', ?5, NULL, ?6)",
                )
                .bind(tenant.to_string())
                .bind(uuid::Uuid::now_v7().to_string())
                .bind(entity_type)
                .bind(public_id)
                .bind(version)
                .bind(occurred_at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true))
                .execute(&pool)
                .await
                .expect("activity");
            })
        },
    );
    conformance::run(
        store,
        objects,
        uuid::Uuid::now_v7(),
        uuid::Uuid::now_v7(),
        write_activity,
        // The engine-events consumer runs in the PostgreSQL worker only.
        None,
    )
    .await;
}
