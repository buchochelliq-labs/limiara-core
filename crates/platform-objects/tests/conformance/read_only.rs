//! Read-only fields and fields imported with their identity, on every
//! backend (ADR 0035 slice 3). A read-only field shows its values but no
//! member changes them, administrators included; only an import sets them,
//! and an administrator may make the field editable again. The migrator
//! adds workspace fields with the id they had elsewhere, to dormant objects
//! too, and asking again changes nothing.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use chrono::Utc;
use platform_objects::import::ImportedRecord;
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const DEAL: &str = "custom:deal";
const LEGACY: &str = "custom:legacy_code";

fn refused_as_read_only(result: Result<Record, ObjectError>) -> bool {
    matches!(
        result,
        Err(ObjectError::Refused(code, issues))
            if code == FIELD_NOT_WRITABLE && issues.iter().any(|issue| issue.field == LEGACY)
    )
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let member = Uuid::now_v7();
    let admin = service(&store, caller(tenant, member, &ADMIN_PERMISSIONS, &[]));
    let migrator = service(&store, ObjectCaller::migrator(tenant, member));
    admin
        .create_object(object("deal", "Deal"), context())
        .await
        .expect("object");
    let mut legacy = field("legacy_code", FieldType::Text);
    legacy.read_only = true;
    let created = admin
        .create_field(DEAL, legacy, context())
        .await
        .expect("a read-only field");
    assert!(created.read_only);
    let (deal, _) = admin.describe(DEAL).await.expect("describe");
    assert!(deal.field(LEGACY).expect("field").read_only);
    assert_eq!(
        FieldSecurity::for_caller(&caller(tenant, member, &ADMIN_PERMISSIONS, &[]))
            .field(deal.field(LEGACY).expect("field")),
        FieldAccess {
            read: true,
            edit: false
        },
        "shown, never changed, administrators included"
    );
    assert!(
        !FieldSecurity::system()
            .field(deal.field(LEGACY).expect("field"))
            .edit
    );

    // --- No member writes it ------------------------------------------------
    assert!(refused_as_read_only(
        admin
            .create_record(
                DEAL,
                &body(json!({"name": "Acme", LEGACY: "A-1"})),
                context()
            )
            .await
    ));
    // --- An import does ----------------------------------------------------
    let now = Utc::now();
    let imported = ImportedRecord {
        id: Uuid::now_v7(),
        public_id: platform_id::PublicId::new(&deal.key_prefix, 7)
            .expect("id")
            .as_str()
            .to_owned(),
        values: body(json!({"name": "Acme", LEGACY: "A-1"})),
        owner_id: Some(member),
        version: 1,
        created_at: now,
        created_by: Some(member),
        updated_at: now,
        updated_by: Some(member),
        archived_at: None,
        deleted_at: None,
        history: Vec::new(),
    };
    migrator
        .import_records(DEAL, vec![imported.clone()], 0, context())
        .await
        .expect("an import sets it");
    let acme = admin
        .get_record(DEAL, &imported.public_id, false)
        .await
        .expect("acme");
    assert_eq!(acme.values[LEGACY], json!("A-1"), "shown");
    assert!(refused_as_read_only(
        admin
            .update_record(
                DEAL,
                &acme.public_id,
                acme.version,
                &body(json!({LEGACY: "A-2"})),
                context()
            )
            .await
    ));
    // Nor does an automation: none may be defined to set it.
    let refused = admin
        .create_automation(
            DEAL,
            serde_json::from_value(json!({
                "name": "stamp_code", "trigger": "create_or_update", "timing": "before_save",
                "actions": [{"type": "update_record", "values": [
                    {"field": LEGACY, "formula": "'X'"}]}]}))
            .expect("automation"),
            context(),
        )
        .await
        .expect_err("an automation setting a read-only field");
    assert!(
        format!("{refused:?}").contains("automations.field_invalid"),
        "{refused:?}"
    );
    // Other fields change as ever, and the value stays.
    let renamed = admin
        .update_record(
            DEAL,
            &acme.public_id,
            acme.version,
            &body(json!({"name": "Acme Ltd", LEGACY: "A-1"})),
            context(),
        )
        .await
        .expect("other fields");
    assert_eq!(renamed.values[LEGACY], json!("A-1"));

    // --- An administrator may make it editable again -----------------------
    let current = deal.field(LEGACY).expect("field");
    admin
        .update_field(
            DEAL,
            LEGACY,
            serde_json::from_value(
                json!({"expected_version": current.version, "read_only": false}),
            )
            .expect("update"),
            context(),
        )
        .await
        .expect("editable again");
    let edited = admin
        .update_record(
            DEAL,
            &renamed.public_id,
            renamed.version,
            &body(json!({LEGACY: "A-2"})),
            context(),
        )
        .await
        .expect("now it changes");
    assert_eq!(edited.values[LEGACY], json!("A-2"));

    // --- A field an automation sets does not become read-only -------------
    admin
        .create_field(DEAL, field("stage_code", FieldType::Text), context())
        .await
        .expect("an editable field");
    admin
        .create_automation(
            DEAL,
            serde_json::from_value(json!({
                "name": "stamp_stage", "trigger": "create_or_update", "timing": "before_save",
                "actions": [{"type": "update_record", "values": [
                    {"field": "custom:stage_code", "formula": "'S'"}]}]}))
            .expect("automation"),
            context(),
        )
        .await
        .expect("an automation setting it");
    let (deal, _) = admin.describe(DEAL).await.expect("describe");
    let stage = deal.field("custom:stage_code").expect("stage");
    assert!(matches!(
        admin
            .update_field(
                DEAL,
                "custom:stage_code",
                serde_json::from_value(
                    json!({"expected_version": stage.version, "read_only": true})
                )
                .expect("update"),
                context(),
            )
            .await,
        Err(ObjectError::Conflict("objects.field_in_use"))
    ));
    // So records still save.
    admin
        .create_record(DEAL, &body(json!({"name": "Initech"})), context())
        .await
        .expect("saves as before");

    // --- The migrator adds fields with their identity -----------------------
    let manifest = plugin_contract::Manifest::parse_toml(
        r#"
manifest_version = 1
id = "example.vault"
name = "Vault"
version = "0.1.0"
description = "Vault"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[[objects]]
name = "safe"
label = "Safe"
plural_label = "Safes"
key_prefix = "vlt"
dormant = true
"#,
    )
    .expect("manifest");
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, member, "example.vault"),
    );
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    let id = Uuid::now_v7();
    let mut badge = field("badge", FieldType::Text);
    badge.read_only = true;
    // Behind a read permission the migrator does not hold: an import is
    // system context, so the rule below still names it.
    badge.read_permission = Some("vault.badges.read".into());
    assert!(matches!(
        admin
            .import_field("example.vault:safe", id, badge.clone(), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    let added = migrator
        .import_field("example.vault:safe", id, badge.clone(), context())
        .await
        .expect("onto a dormant object");
    assert_eq!(
        (added.id, added.api_name.as_str(), added.read_only),
        (id, "custom:badge", true)
    );
    let again = migrator
        .import_field("example.vault:safe", id, badge, context())
        .await
        .expect("again");
    assert_eq!(
        (again.id, again.version, again.api_name.as_str()),
        (added.id, added.version, added.api_name.as_str()),
        "asked again, nothing changes"
    );
    // So does a validation rule, by name.
    let rule = || -> CreateValidationRule {
        serde_json::from_value(json!({
            "name": "badge_long_enough",
            "condition": "AND(NOT(ISBLANK(custom:badge)), LEN(custom:badge) < 3)",
            "message": "A badge has at least 3 characters.",
            "error_field": "custom:badge",
        }))
        .expect("rule")
    };
    assert!(matches!(
        admin
            .import_validation_rule("example.vault:safe", rule(), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    let first = migrator
        .import_validation_rule("example.vault:safe", rule(), context())
        .await
        .expect("onto a dormant object");
    let second = migrator
        .import_validation_rule("example.vault:safe", rule(), context())
        .await
        .expect("again");
    assert_eq!(first.id, second.id, "asked again, nothing changes");
    installer
        .wake_plugin_objects("example.vault", &["example.vault:safe"], context())
        .await
        .expect("wake");
    let (safe, _) = admin.describe("example.vault:safe").await.expect("safe");
    assert_eq!(
        safe.fields
            .iter()
            .filter(|field| field.api_name == "custom:badge")
            .map(|field| field.id)
            .collect::<Vec<_>>(),
        vec![id]
    );
    assert_eq!(
        admin
            .validation_rules("example.vault:safe")
            .await
            .expect("rules")
            .iter()
            .map(|rule| rule.name.as_str())
            .collect::<Vec<_>>(),
        vec!["badge_long_enough"]
    );
}
