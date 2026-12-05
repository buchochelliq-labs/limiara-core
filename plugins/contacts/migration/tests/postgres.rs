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
    let tenants = [
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    ];
    for tenant in tenants {
        sqlx::query("INSERT INTO tenants (id, display_name) VALUES ($1, 'Contacts migration')")
            .bind(tenant)
            .execute(&migrator)
            .await
            .expect("tenant");
    }
    // The engine-events consumer runs on a pool of one connection: it must
    // need nothing but the inbox's own transaction, as the worker's
    // smallest supported pool (`max_connections: 1`) allows.
    let app_for_events = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .connect(&std::env::var("PLATFORM_TEST_DATABASE_URL").expect("database url"))
        .await
        .expect("connect");
    let store: Arc<dyn ContactsStore> = Arc::new(PostgresContactsStore::new(app.clone()));
    let objects: Arc<dyn ObjectStore> = Arc::new(PostgresObjectStore::new(app.clone()));
    let project: conformance::Project = Some(Arc::new({
        let app = app.clone();
        move |tenant| {
            let app = app.clone();
            Box::pin(async move { project(&app, tenant).await })
        }
    }));
    conformance::cutover(store.clone(), objects.clone(), tenants[2], project.clone()).await;
    let audits: conformance::Audits = Arc::new({
        let migrator = migrator.clone();
        move |tenant, action| {
            let migrator = migrator.clone();
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT actor_id, metadata FROM audit_log \
                     WHERE tenant_id = $1 AND action = $2 ORDER BY occurred_at",
                )
                .bind(tenant)
                .bind(action)
                .fetch_all(&migrator)
                .await
                .expect("audit")
            })
        }
    });
    conformance::rollback(store.clone(), objects.clone(), tenants[3], project, audits).await;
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
    let translate: conformance::Translate = Some(Arc::new({
        let (app, migrator) = (app_for_events, migrator.clone());
        move |tenant| {
            let (app, migrator) = (app.clone(), migrator.clone());
            Box::pin(async move { translate(&app, &migrator, tenant).await })
        }
    }));
    conformance::run(
        store,
        objects,
        tenants[0],
        tenants[1],
        write_activity,
        translate,
    )
    .await;
}

/// The engine field events a workspace published, oldest first, each run
/// through Contacts' engine-events consumer in the workspace and Contacts
/// execution context, as the worker delivers them; then the v1 events the
/// consumer published for them.
async fn translate(
    app: &sqlx::PgPool,
    migrator: &sqlx::PgPool,
    tenant: Uuid,
) -> Vec<(String, serde_json::Value, Uuid)> {
    use platform_inbox::EventHandler;
    let engine: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE tenant_id = $1 \
           AND event_type IN ('platform.objects.field-created.v1', \
                              'platform.objects.field-updated.v1') \
         ORDER BY created_at, id",
    )
    .bind(tenant)
    .fetch_all(migrator)
    .await
    .expect("engine events");
    let consumer = contacts_plugin::worker::EngineEventsConsumer;
    let mut handled = Vec::new();
    for envelope in engine {
        let event: platform_events::EventEnvelope =
            serde_json::from_value(envelope).expect("an envelope");
        // The engine names the field by id as well as by name.
        assert!(
            event.payload["field_id"]
                .as_str()
                .is_some_and(|id| id.parse::<Uuid>().is_ok()),
            "{}",
            event.payload
        );
        let mut tx = app.begin().await.expect("begin");
        sqlx::query(
            "SELECT set_config('app.tenant_id', $1, true), \
                    set_config('app.plugin_id', 'platform.contacts', true)",
        )
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("context");
        consumer.handle(&mut tx, &event).await.expect("translated");
        tx.commit().await.expect("commit");
        handled.push(event.id);
    }
    let published: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT envelope FROM outbox WHERE tenant_id = $1 \
           AND event_type LIKE 'platform.contacts.custom-field-definition-%' \
         ORDER BY created_at, id",
    )
    .bind(tenant)
    .fetch_all(migrator)
    .await
    .expect("v1 events");
    published
        .into_iter()
        .map(|envelope| {
            serde_json::from_value::<platform_events::EventEnvelope>(envelope).expect("envelope")
        })
        // Those the consumer published, not the typed store before it.
        .filter_map(|event| {
            let cause = event.causation_id.filter(|cause| handled.contains(cause))?;
            Some((event.event_type, event.payload, cause))
        })
        .collect()
}

/// Runs the workspace's Contacts events the activity timeline has not
/// projected through its consumer, oldest first, each with its inbox marker
/// in the workspace and Contacts execution context, as the worker does.
async fn project(app: &sqlx::PgPool, tenant: Uuid) {
    use platform_inbox::EventHandler;
    // Read in the workspace: the inbox shows its markers only there.
    let mut tx = app.begin().await.expect("begin");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("context");
    let pending: Vec<serde_json::Value> = sqlx::query_scalar(
        "SELECT o.envelope FROM outbox o WHERE o.tenant_id = $1 \
           AND o.event_type ~ '^platform\\.contacts\\.(person|organisation)-' \
           AND NOT EXISTS (SELECT 1 FROM inbox i WHERE i.tenant_id = o.tenant_id \
                             AND i.consumer_id = $2 AND i.event_id = o.id) \
         ORDER BY o.created_at, o.id",
    )
    .bind(tenant)
    .bind(contacts_plugin::worker::ACTIVITY_TIMELINE_CONSUMER_ID)
    .fetch_all(&mut *tx)
    .await
    .expect("pending events");
    tx.commit().await.expect("commit");
    let consumer = contacts_plugin::worker::ActivityTimelineConsumer;
    for envelope in pending {
        let event: platform_events::EventEnvelope =
            serde_json::from_value(envelope).expect("an envelope");
        let mut tx = app.begin().await.expect("begin");
        sqlx::query(
            "SELECT set_config('app.tenant_id', $1, true), \
                    set_config('app.plugin_id', 'platform.contacts', true)",
        )
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("context");
        sqlx::query("INSERT INTO inbox (tenant_id, consumer_id, event_id) VALUES ($1, $2, $3)")
            .bind(tenant)
            .bind(contacts_plugin::worker::ACTIVITY_TIMELINE_CONSUMER_ID)
            .bind(event.id)
            .execute(&mut *tx)
            .await
            .expect("marker");
        consumer.handle(&mut tx, &event).await.expect("projected");
        tx.commit().await.expect("commit");
    }
}
