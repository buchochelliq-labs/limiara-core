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
        expected_version,
        ..UpdateWorkspaceSettings::default()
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

    check_values(&store, tenant, &admin).await;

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

fn issue_code(error: &ObjectError) -> &'static str {
    match error {
        ObjectError::Validation(issues) => issues[0].code,
        ObjectError::Refused(code, _) => code,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// A form's check of one typed value: read as a save reads it, with a
/// phone number's kind and country, and only for a field the member may
/// set.
async fn check_values(store: &Arc<dyn ObjectStore>, tenant: Uuid, admin: &ObjectService) {
    let checked = admin
        .check_value("custom:client", "custom:phone", &json!("912345678"))
        .await
        .expect("a mobile");
    assert_eq!(checked.value, json!("+351 912 345 678"));
    let phone = checked.phone.expect("phone details");
    assert_eq!(phone.kind, "mobile");
    assert_eq!(phone.country.as_deref(), Some("PT"));
    let checked = admin
        .check_value("custom:client", "custom:office", &json!("213 456 789"))
        .await
        .expect("a landline");
    assert_eq!(checked.value, json!("+351 21 345 6789"));
    assert_eq!(checked.phone.map(|phone| phone.kind), Some("landline"));
    // An empty value clears the field.
    let checked = admin
        .check_value("custom:client", "custom:phone", &json!("  "))
        .await
        .expect("empty");
    assert_eq!(checked.value, serde_json::Value::Null);
    assert_eq!(checked.phone, None);
    for (field, typed, code) in [
        ("custom:phone", json!("123"), "records.phone_invalid"),
        ("custom:phone", json!(12), "records.value_type"),
        ("custom:nothing", json!("1"), "records.field_unknown"),
        ("name", json!("Ana"), "records.field_unknown"),
    ] {
        let error = admin
            .check_value("custom:client", field, &typed)
            .await
            .expect_err("refused");
        assert_eq!(issue_code(&error), code, "{field} {typed}");
    }
    let long = "9".repeat(platform_objects::value_check::CHECK_VALUE_MAX + 1);
    let error = admin
        .check_value("custom:client", "custom:phone", &json!(long))
        .await
        .expect_err("too long");
    assert_eq!(issue_code(&error), "records.value_too_long");

    // Field-level security and object permissions apply as on a save.
    let mut desk = field("desk", FieldType::Phone);
    desk.write_permission = Some("clients.desk.write".into());
    let mut private = field("private", FieldType::Phone);
    private.read_permission = Some("clients.private.read".into());
    for definition in [desk, private] {
        admin
            .create_field("custom:client", definition, context())
            .await
            .expect("guarded field");
    }
    let (staff, viewers) = (Uuid::now_v7(), Uuid::now_v7());
    for (role, flags) in [
        (
            staff,
            AccessFlags {
                read: true,
                create: true,
                ..AccessFlags::default()
            },
        ),
        (
            viewers,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
        ),
    ] {
        admin
            .set_object_permission("custom:client", role, flags, context())
            .await
            .expect("access");
    }
    let member = service(store, caller(tenant, Uuid::now_v7(), &[], &[staff]));
    member
        .check_value("custom:client", "custom:phone", &json!("912345678"))
        .await
        .expect("a member who creates clients");
    let error = member
        .check_value("custom:client", "custom:desk", &json!("912345678"))
        .await
        .expect_err("not writable");
    assert_eq!(issue_code(&error), FIELD_NOT_WRITABLE);
    let error = member
        .check_value("custom:client", "custom:private", &json!("912345678"))
        .await
        .expect_err("not readable");
    assert_eq!(issue_code(&error), "records.field_unknown");
    let viewer = service(store, caller(tenant, Uuid::now_v7(), &[], &[viewers]));
    assert!(matches!(
        viewer
            .check_value("custom:client", "custom:phone", &json!("912345678"))
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    let stranger = service(store, caller(tenant, Uuid::now_v7(), &[], &[]));
    assert!(matches!(
        stranger
            .check_value("custom:client", "custom:phone", &json!("912345678"))
            .await,
        Err(ObjectError::NotFound)
    ));
}
