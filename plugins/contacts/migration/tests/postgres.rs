//! The migration between the PostgreSQL Contacts and engine stores, as the
//! server runs it: the platform's application role, forced row-level
//! security, and the Contacts and engine execution contexts.

mod conformance;

use contacts_plugin::store::{ContactsStore, PostgresContactsStore};
use platform_objects::store::postgres::PostgresObjectStore;
use platform_objects::ObjectStore;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use uuid::Uuid;

#[test]
#[ignore = "requires scripts/test-plugin-runtime.sh PostgreSQL fixture"]
fn a_postgres_workspace_moves_to_the_engine() {
    conformance::on_large_stack(postgres_workspace);
}

async fn postgres_workspace() {
    let connect = |name: &'static str| async move {
        PgPoolOptions::new()
            .max_connections(4)
            .connect(&std::env::var(name).expect(name))
            .await
            .expect("connect")
    };
    let app = connect("PLATFORM_TEST_DATABASE_URL").await;
    let migrator = connect("PLATFORM_TEST_MIGRATOR_DATABASE_URL").await;
    let tenants = [Uuid::now_v7(), Uuid::now_v7()];
    for tenant in tenants {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Contacts migration')")
            .bind(tenant)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    let store: Arc<dyn ContactsStore> = Arc::new(PostgresContactsStore::new(app.clone()));
    let objects: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    // Activity goes in as the worker's projection writes it: in the
    // workspace and the Contacts execution context.
    let write_activity: conformance::WriteActivity = Arc::new(
        move |tenant, entity_type, public_id, version, occurred_at| {
            let app = app.clone();
            Box::pin(async move {
                let mut tx = app.begin().await.expect("begin");
                sqlx::query(
                    "SELECT set_config('app.tenant_id', $1, true), \
                            set_config('app.plugin_id', 'platform.contacts', true)",
                )
                .bind(tenant.to_string())
                .execute(&mut *tx)
                .await
                .expect("context");
                let event = Uuid::now_v7();
                sqlx::query(
                    "INSERT INTO p_contacts.activity (tenant_id, event_id, entity_type, \
                       entity_public_id, action, entity_version, actor_id, correlation_id, \
                       occurred_at) \
                     VALUES ($1, $2, $3, $4, 'updated', $5, NULL, $2, $6)",
                )
                .bind(tenant)
                .bind(event)
                .bind(entity_type)
                .bind(public_id)
                .bind(version)
                .bind(occurred_at)
                .execute(&mut *tx)
                .await
                .expect("activity");
                tx.commit().await.expect("commit");
            })
        },
    );
    conformance::run(store, objects, tenants[0], tenants[1], write_activity).await;
}
