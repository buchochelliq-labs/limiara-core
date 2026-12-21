//! Phone numbers on every backend: read in the workspace's country wherever
//! one is typed (record values, field defaults, quick action presets and
//! filters), and still found by a filter when kept as written by an import
//! or from before numbers were checked.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use chrono::Utc;
use platform_id::PublicId;
use platform_objects::import::ImportedRecord;
use platform_objects::service::ListRecords;
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

fn zone(time_zone: &str, expected_version: i64) -> UpdateWorkspaceSettings {
    UpdateWorkspaceSettings {
        time_zone: Some(Some(time_zone.to_owned())),
        default_theme: None,
        expected_version,
    }
}

/// The names of the records a filter on `custom:phone` finds.
async fn filtered(service: &ObjectService, phone: &str) -> Vec<String> {
    let mut found: Vec<String> = service
        .list_records(
            "custom:client",
            ListRecords {
                filters: vec![("custom:phone".into(), phone.into())],
                ..ListRecords::default()
            },
        )
        .await
        .unwrap_or_else(|error| panic!("{phone}: {error:?}"))
        .records
        .into_iter()
        .map(|record| record.name)
        .collect();
    found.sort();
    found
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    admin
        .update_workspace_settings(zone("Europe/Lisbon", 0), context())
        .await
        .expect("Lisbon");
    admin
        .create_object(object("client", "Client"), context())
        .await
        .expect("client");
    let mut phone = field("phone", FieldType::Phone);
    phone.indexed = true;
    admin
        .create_field("custom:client", phone, context())
        .await
        .expect("phone");

    // A default is read in the workspace's country, as a typed value is.
    let mut office = field("office", FieldType::Phone);
    office.default_value = Some(json!("213 456 789"));
    let office = admin
        .create_field("custom:client", office, context())
        .await
        .expect("a national default");
    assert_eq!(office.default_value, Some(json!("+351 21 345 6789")));

    // So is a quick action's preset, on create and on update.
    let action: CreateQuickAction = serde_json::from_value(json!({
        "name": "call_desk", "label": "Call desk", "kind": "update",
        "fields": ["name"], "presets": {"custom:phone": "912345678"}
    }))
    .expect("action");
    let action = admin
        .create_quick_action("custom:client", action, context())
        .await
        .expect("a national preset");
    assert_eq!(action.presets["custom:phone"], json!("+351 912 345 678"));
    let change: UpdateQuickAction = serde_json::from_value(json!({
        "expected_version": action.version, "presets": {"custom:phone": "961 234 567"}
    }))
    .expect("change");
    let action = admin
        .update_quick_action("custom:client", "call_desk", change, context())
        .await
        .expect("a national preset on update");
    assert_eq!(action.presets["custom:phone"], json!("+351 961 234 567"));

    // A typed number is kept international, and found however it is typed.
    admin
        .create_record(
            "custom:client",
            &body(json!({"name": "Ana", "custom:phone": "912345678"})),
            context(),
        )
        .await
        .expect("Ana");
    for typed in ["912345678", "+351 912 345 678", "+351912345678"] {
        assert_eq!(filtered(&admin, typed).await, ["Ana"], "{typed}");
    }

    // Numbers an import kept as written are found by that text: one its
    // country's plan does not have, and one written as before the check.
    let (client, _) = admin.describe("custom:client").await.expect("client");
    let migrator = service(&store, ObjectCaller::migrator(tenant, Uuid::now_v7()));
    let now = Utc::now();
    let imported = |sequence: u64, name: &str, phone: &str| ImportedRecord {
        id: Uuid::now_v7(),
        public_id: PublicId::new(&client.key_prefix, sequence)
            .expect("id")
            .as_str()
            .to_owned(),
        values: body(json!({"name": name, "custom:phone": phone})),
        owner_id: None,
        version: 1,
        created_at: now,
        created_by: None,
        updated_at: now,
        updated_by: None,
        archived_at: None,
        deleted_at: None,
        history: Vec::new(),
    };
    migrator
        .import_records(
            "custom:client",
            vec![
                imported(500, "Bruno", "(555) 0100"),
                imported(501, "Carla", "91234567"),
            ],
            501,
            context(),
        )
        .await
        .expect("import");
    assert_eq!(filtered(&admin, "(555) 0100").await, ["Bruno"]);
    assert_eq!(filtered(&admin, "91234567").await, ["Carla"]);
    // Text that is no phone number at all is still refused.
    match admin
        .list_records(
            "custom:client",
            ListRecords {
                filters: vec![("custom:phone".into(), "call me".into())],
                ..ListRecords::default()
            },
        )
        .await
    {
        Err(ObjectError::Validation(issues)) => {
            assert_eq!(issues[0].code, "records.phone_invalid");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    // A time zone's older name gives its country too.
    let settings = admin.workspace_settings().await.expect("settings");
    admin
        .update_workspace_settings(zone("Europe/Kiev", settings.version), context())
        .await
        .expect("Kiev");
    let record = admin
        .create_record(
            "custom:client",
            &body(json!({"name": "Dmytro", "custom:phone": "050 123 4567"})),
            context(),
        )
        .await
        .expect("a Ukrainian number read in Ukraine");
    assert_eq!(record.values["custom:phone"], json!("+380 50 123 4567"));
}
