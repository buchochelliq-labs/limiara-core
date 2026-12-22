//! What a replica keeps of each unsent change (ADR 0041 §8) goes with the
//! record and with the change: a purged record and an expired change leave
//! none of it behind. Replicas only, so SQLite only.

use super::*;
use chrono::{Duration, Utc};

pub async fn run(store: Arc<dyn ObjectStore>) {
    let tenant = Uuid::now_v7();
    let device = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    )
    .with_replica()
    .with_client_ids();
    device
        .create_object(object("account", "Account"), context())
        .await
        .expect("account");
    device
        .create_field("custom:account", field("tier", FieldType::Text), context())
        .await
        .expect("tier");
    let account = "custom:account";

    // A record made and edited offline, then deleted and purged.
    let purged = device
        .create_record(account, &body(json!({"name": "Acme"})), context())
        .await
        .expect("created");
    let purged = device
        .update_record(
            account,
            &purged.public_id,
            purged.version,
            &body(json!({"custom:tier": "gold"})),
            context(),
        )
        .await
        .expect("edited");
    device
        .delete_record(account, &purged.public_id, purged.version, context())
        .await
        .expect("deleted");
    // A record whose changes expire.
    let expired = device
        .create_record(account, &body(json!({"name": "Globex"})), context())
        .await
        .expect("created");

    let mut tx = store.begin(tenant).await.expect("tx");
    for id in [purged.id, expired.id] {
        assert!(
            !tx.change_values(id, 0).await.expect("values").is_empty(),
            "each change keeps what it wrote"
        );
    }
    tx.purge_records(&[purged.id]).await.expect("purged");
    assert!(
        tx.change_values(purged.id, 0)
            .await
            .expect("values")
            .is_empty(),
        "a purged record keeps none of its changes' values"
    );
    tx.expire_changes(Utc::now() + Duration::hours(1))
        .await
        .expect("expired");
    assert!(
        tx.change_values(expired.id, 0)
            .await
            .expect("values")
            .is_empty(),
        "an expired change keeps none of its values"
    );
    tx.commit().await.expect("commit");
}
