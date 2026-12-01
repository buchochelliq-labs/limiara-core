//! Plugin settings on fields, on every backend: a JSON object the plugin
//! that declared a field's object keeps for the field. Only that plugin's
//! own routes (a member's caller marked `through_plugin`) and the migrator
//! (importing a field, or bringing it in line again) write it; the engine's routes cannot, other plugins cannot, and objects
//! no plugin declared take none. It is never serialised for clients.

use super::{caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const SAFE: &str = "example.vault:safe";

fn invalid(result: Result<FieldDefinition, ObjectError>) -> bool {
    matches!(result, Err(ObjectError::Validation(issues))
        if issues.iter().any(|issue| issue.code == "objects.plugin_settings_invalid"))
}

fn update(version: i64, settings: Option<Option<Value>>) -> UpdateField {
    let mut change: UpdateField =
        serde_json::from_value(json!({"expected_version": version})).expect("update");
    change.plugin_settings = settings;
    change
}

async fn stored(service: &ObjectService, name: &str) -> FieldDefinition {
    let (object, _) = service.describe(SAFE).await.expect("describe");
    object.field(name).cloned().expect("field")
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let member = Uuid::now_v7();
    let admin = service(&store, caller(tenant, member, &ADMIN_PERMISSIONS, &[]));
    let through = |plugin: &str| {
        service(
            &store,
            caller(tenant, member, &ADMIN_PERMISSIONS, &[]).through_plugin(plugin),
        )
    };
    let vault = through("example.vault");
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
    installer
        .resume_plugin_objects("example.vault", context())
        .await
        .expect("resume");
    let settings = json!({"shown_as": "json", "status": "active"});
    let with = |name: &str, settings: &Value| {
        let mut definition = field(name, FieldType::LongText);
        definition.plugin_settings = Some(settings.clone());
        definition
    };

    // --- Who may write them --------------------------------------------------
    for refused in [admin.clone(), through("example.other")] {
        let result = refused
            .create_field(SAFE, with("notes", &settings), context())
            .await;
        assert!(
            matches!(result, Err(ObjectError::PermissionDenied)),
            "{result:?}"
        );
    }
    let plain = admin
        .create_field(SAFE, field("plain", FieldType::Text), context())
        .await
        .expect("a field without settings");
    assert_eq!(plain.plugin_settings, None);
    let notes = vault
        .create_field(SAFE, with("notes", &settings), context())
        .await
        .expect("through the declaring plugin's routes");
    assert_eq!(notes.plugin_settings.as_ref(), Some(&settings));
    assert_eq!(
        stored(&admin, "custom:notes").await.plugin_settings,
        Some(settings.clone()),
        "kept by the store"
    );
    // Never serialised for clients or devices.
    let shown = serde_json::to_value(&notes).expect("serialise");
    assert!(shown.get("plugin_settings").is_none());
    // An object no plugin declared takes none.
    admin
        .create_object(object("project", "Project"), context())
        .await
        .expect("project");
    assert!(matches!(
        vault
            .create_field("custom:project", with("notes", &settings), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));

    // --- What they may be ----------------------------------------------------
    for bad in [
        json!(["a list"]),
        json!("text"),
        json!({"big": "x".repeat(17 * 1024)}),
    ] {
        assert!(invalid(
            vault.create_field(SAFE, with("bad", &bad), context()).await
        ));
    }

    // --- Changing them -------------------------------------------------------
    assert!(matches!(
        admin
            .update_field(
                SAFE,
                "custom:notes",
                update(notes.version, Some(Some(json!({})))),
                context()
            )
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    // Nor may anyone else remove them.
    for refused in [admin.clone(), through("example.other")] {
        let result = refused
            .update_field(
                SAFE,
                "custom:notes",
                update(notes.version, Some(None)),
                context(),
            )
            .await;
        assert!(
            matches!(result, Err(ObjectError::PermissionDenied)),
            "{result:?}"
        );
    }
    assert_eq!(
        stored(&admin, "custom:notes").await.plugin_settings,
        Some(settings.clone()),
        "still there"
    );
    // An administrator's other changes keep them.
    let mut relabel = update(notes.version, None);
    relabel.label = Some("Notes".into());
    let relabelled = admin
        .update_field(SAFE, "custom:notes", relabel, context())
        .await
        .expect("relabel");
    assert_eq!(relabelled.plugin_settings, Some(settings.clone()));
    let replaced_with = json!({"shown_as": "textarea"});
    let replaced = vault
        .update_field(
            SAFE,
            "custom:notes",
            update(relabelled.version, Some(Some(replaced_with.clone()))),
            context(),
        )
        .await
        .expect("replace");
    assert_eq!(replaced.version, relabelled.version + 1);
    assert_eq!(
        stored(&admin, "custom:notes").await.plugin_settings,
        Some(replaced_with)
    );
    assert!(invalid(
        vault
            .update_field(
                SAFE,
                "custom:notes",
                update(replaced.version, Some(Some(json!(7)))),
                context()
            )
            .await
    ));
    let removed = vault
        .update_field(
            SAFE,
            "custom:notes",
            update(replaced.version, Some(None)),
            context(),
        )
        .await
        .expect("remove");
    assert_eq!(removed.plugin_settings, None);
    assert_eq!(stored(&admin, "custom:notes").await.plugin_settings, None);

    // --- The migrator brings them with the field --------------------------
    let migrator = service(&store, ObjectCaller::migrator(tenant, member));
    let id = Uuid::now_v7();
    let first = json!({"shown_as": "json"});
    let imported = migrator
        .import_field(SAFE, id, with("payload", &first), context())
        .await
        .expect("import");
    assert_eq!(imported.plugin_settings, Some(first.clone()));
    let again = migrator
        .reconcile_imported_field(SAFE, id, with("payload", &first), context())
        .await
        .expect("again");
    assert_eq!(again.version, imported.version, "unchanged, untouched");
    let second = json!({"shown_as": "json", "status": "disabled"});
    let changed = migrator
        .reconcile_imported_field(SAFE, id, with("payload", &second), context())
        .await
        .expect("changed");
    assert_eq!(changed.version, imported.version + 1);
    assert_eq!(
        stored(&admin, "custom:payload").await.plugin_settings,
        Some(second)
    );
}
