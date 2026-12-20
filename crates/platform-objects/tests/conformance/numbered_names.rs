//! Auto-numbered record names on every backend (ADR 0045 E4). An object may
//! have the engine name each new record with a prefix and the object's next
//! number; writes to the name are then refused. A device gives an offline
//! record a provisional name and the server numbers it on sync.

use super::{body, caller, codes, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const VISIT: &str = "custom:visit";

fn change(version: i64, name_auto: Value) -> UpdateObject {
    serde_json::from_value(json!({"expected_version": version, "name_auto": name_auto}))
        .expect("object change")
}

async fn numbered(engine: &ObjectService, name_auto: Value) {
    let version = engine.describe(VISIT).await.expect("describe").0.version;
    engine
        .update_object(VISIT, change(version, name_auto), context())
        .await
        .expect("number names");
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    admin
        .create_object(object("visit", "Visit"), context())
        .await
        .expect("object");
    admin
        .create_field(VISIT, field("note", FieldType::Text), context())
        .await
        .expect("field");
    let before = admin
        .create_record(VISIT, &body(json!({"name": "Before"})), context())
        .await
        .expect("named by hand");

    // --- The declaration is checked ----------------------------------------
    let version = admin.describe(VISIT).await.expect("describe").0.version;
    for refused in [
        json!({"prefix": "V-", "digits": 0}),
        json!({"prefix": "V-", "digits": 11}),
        json!({"prefix": "ELEVEN-CHAR", "digits": 4}),
        json!({"prefix": "V~", "digits": 4}),
        json!({"prefix": " V", "digits": 4}),
    ] {
        let error = admin
            .update_object(VISIT, change(version, refused.clone()), context())
            .await
            .expect_err("refused");
        assert_eq!(codes(&error), ["objects.name_auto_invalid"], "{refused}");
    }
    numbered(&admin, json!({"prefix": "V-", "digits": 4})).await;

    // --- New records are numbered; the name cannot be written --------------
    let first = admin
        .create_record(VISIT, &body(json!({"custom:note": "a"})), context())
        .await
        .expect("numbered");
    assert_eq!(first.name, "V-0001");
    let second = admin
        .create_record(VISIT, &body(json!({})), context())
        .await
        .expect("numbered");
    assert_eq!(second.name, "V-0002");
    let refused = admin
        .create_record(VISIT, &body(json!({"name": "Mine"})), context())
        .await
        .expect_err("the name is numbered");
    assert_eq!(codes(&refused), ["objects.name_numbered"]);
    let refused = admin
        .update_record(
            VISIT,
            &first.public_id,
            first.version,
            &body(json!({"name": "Mine"})),
            context(),
        )
        .await
        .expect_err("the name is numbered");
    assert_eq!(codes(&refused), ["objects.name_numbered"]);
    let edited = admin
        .update_record(
            VISIT,
            &first.public_id,
            first.version,
            &body(json!({"custom:note": "b"})),
            context(),
        )
        .await
        .expect("other fields change");
    assert_eq!(edited.name, "V-0001");
    // Records made before keep their names.
    assert_eq!(
        admin
            .get_record(VISIT, &before.public_id, false)
            .await
            .expect("before")
            .name,
        "Before"
    );

    // --- Numbered or composed, not both ------------------------------------
    admin
        .create_field(VISIT, field("place", FieldType::Text), context())
        .await
        .expect("field");
    let version = admin.describe(VISIT).await.expect("describe").0.version;
    let both: UpdateObject = serde_json::from_value(json!({
        "expected_version": version,
        "name_from": {"fields": ["custom:note", "custom:place"]}
    }))
    .expect("change");
    let error = admin
        .update_object(VISIT, both, context())
        .await
        .expect_err("not both");
    assert_eq!(codes(&error), ["objects.name_auto_invalid"]);

    // --- Automations cannot write the name ---------------------------------
    let sets_name: CreateAutomation = serde_json::from_value(json!({
        "name": "rename", "trigger": "create", "timing": "before_save",
        "actions": [{"type": "update_record", "values": [{"field": "name", "formula": "'x'"}]}]
    }))
    .expect("automation");
    let error = admin
        .create_automation(VISIT, sets_name, context())
        .await
        .expect_err("the name is numbered");
    assert!(!codes(&error).is_empty(), "{error:?}");

    // --- Turned off and on again, numbers carry on -------------------------
    numbered(&admin, Value::Null).await;
    let by_hand = admin
        .create_record(VISIT, &body(json!({"name": "By hand"})), context())
        .await
        .expect("members write names again");
    assert_eq!(by_hand.name, "By hand");
    numbered(&admin, json!({"prefix": "V-", "digits": 2})).await;
    let third = admin
        .create_record(VISIT, &body(json!({})), context())
        .await
        .expect("numbered");
    assert_eq!(third.name, "V-03");
}

/// A device names an offline record provisionally and pushes no name; the
/// server numbers it, and the device takes the server's name. On SQLite,
/// which devices use; the server is another workspace in the same store.
pub async fn pushed_offline(store: &Arc<dyn ObjectStore>) {
    let member = Uuid::now_v7();
    let permissions = [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION];
    let server = service(store, caller(Uuid::now_v7(), member, &permissions, &[]));
    let device = service(store, caller(Uuid::now_v7(), member, &permissions, &[]))
        .with_replica()
        .with_client_ids();
    for engine in [&server, &device] {
        engine
            .create_object(object("visit", "Visit"), context())
            .await
            .expect("object");
        engine
            .create_field(VISIT, field("note", FieldType::Text), context())
            .await
            .expect("field");
        numbered(engine, json!({"prefix": "V-", "digits": 4})).await;
    }
    // The server has numbered one record already.
    server
        .create_record(VISIT, &body(json!({})), context())
        .await
        .expect("on the server");
    let offline = device
        .create_record(VISIT, &body(json!({"custom:note": "a"})), context())
        .await
        .expect("made offline");
    assert_eq!(offline.name, "V-~0001", "provisional on the device");
    let batch = device.push_queue().await.expect("queue");
    let platform_objects::composite::CompositeOperation::Create { values, .. } =
        &batch.operations[0].operation
    else {
        panic!("a create");
    };
    assert!(
        !values.contains_key("name"),
        "the server numbers it: {values:?}"
    );
    // An edit made while the push is out does not hold the name back.
    device
        .update_record(
            VISIT,
            &offline.public_id,
            offline.version,
            &body(json!({"custom:note": "b"})),
            context(),
        )
        .await
        .expect("edited while out");
    let report = super::push::flush(&device, &server, &batch).await;
    assert!(report.failed.is_empty(), "{report:?}");
    let stored = server
        .get_record(VISIT, &offline.public_id, false)
        .await
        .expect("on the server");
    assert_eq!(stored.name, "V-0002");
    assert_eq!(report.edited_since, vec![offline.public_id.clone()]);
    // The device pushes again until nothing is left, as its sync loop does.
    for _ in 0..3 {
        let batch = device.push_queue().await.expect("queue");
        if batch.is_empty() {
            break;
        }
        let report = super::push::flush(&device, &server, &batch).await;
        assert!(report.failed.is_empty(), "{report:?}");
    }
    assert!(device.push_queue().await.expect("queue").is_empty());
    let local = device
        .get_record(VISIT, &offline.public_id, false)
        .await
        .expect("on the device");
    assert_eq!(local.name, "V-0002", "the device takes the server's number");
    assert_eq!(local.values.get("custom:note"), Some(&json!("b")));
    assert_eq!(
        server
            .get_record(VISIT, &offline.public_id, false)
            .await
            .expect("on the server")
            .values
            .get("custom:note"),
        Some(&json!("b"))
    );
}
