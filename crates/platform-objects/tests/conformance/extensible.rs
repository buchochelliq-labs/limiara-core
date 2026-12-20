//! Workspace values on a plugin's picklist on every backend (ADR 0045 E7):
//! a plugin may mark a picklist `extensible`. Administrators, and those who
//! may customise the object, then add, relabel, reorder, deactivate and
//! remove their own values after the plugin's, and may deactivate the
//! plugin's but not change or remove them. Upgrades keep both choices.

use super::{body, caller, codes, context, field as new_field, object, service, ADMIN_PERMISSIONS};
use platform_objects::service::PLUGIN_OWNED;
use platform_objects::*;
use plugin_contract::ObjectFieldOption;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "example.tracker";
const TICKET: &str = "example.tracker:ticket";
const STATUS: &str = "example.tracker:status";

fn values(version: i64, options: Vec<PicklistOption>) -> UpdateField {
    UpdateField {
        expected_version: version,
        label: None,
        description: None,
        required: None,
        indexed: None,
        searchable: None,
        track_history: None,
        max_length: None,
        options: Some(options),
        default_value: None,
        position: None,
        formula: None,
        lookup_filter: None,
        shown_for: None,
        read_permission: None,
        write_permission: None,
        governance: Default::default(),
        read_only: None,
        reference_objects: None,
        plugin_settings: None,
    }
}

fn option(value: &str, label: &str) -> PicklistOption {
    PicklistOption {
        value: value.into(),
        label: label.into(),
        active: true,
        default: false,
        outcome: OptionOutcome::Open,
        weight: None,
        workspace: false,
    }
}

/// The field's values as (value, label, active, workspace's).
async fn status(who: &ObjectService) -> (i64, Vec<(String, String, bool, bool)>) {
    let (ticket, _) = who.describe(TICKET).await.expect("describe ticket");
    let field = ticket.field(STATUS).expect("status").clone();
    (
        field.version,
        field
            .options
            .iter()
            .map(|option| {
                (
                    option.value.clone(),
                    option.label.clone(),
                    option.active,
                    option.workspace,
                )
            })
            .collect(),
    )
}

fn row(value: &str, label: &str, active: bool, workspace: bool) -> (String, String, bool, bool) {
    (value.into(), label.into(), active, workspace)
}

fn invalid(result: Result<FieldDefinition, ObjectError>) -> Vec<&'static str> {
    codes(&result.expect_err("refused"))
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let member = Uuid::now_v7();
    let admin = service(&store, caller(tenant, member, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, member, PLUGIN),
    );

    // --- A picklist the plugin keeps to itself -------------------------------
    let manifest = super::plugin_objects::fixture();
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let (ticket, _) = admin.describe(TICKET).await.expect("describe ticket");
    let field = ticket.field(STATUS).expect("status").clone();
    assert!(!field.extensible);
    let mut added = field.options.clone();
    added.push(option("custom:waiting", "Waiting"));
    assert!(matches!(
        admin
            .update_field(TICKET, STATUS, values(field.version, added), context())
            .await,
        Err(ObjectError::Conflict(code)) if code == PLUGIN_OWNED
    ));

    // --- The plugin opens it to the workspace's values ----------------------
    let mut extensible = super::plugin_objects::fixture();
    extensible.version = "0.2.0".parse().expect("version");
    let declared = extensible.objects[1]
        .fields
        .iter_mut()
        .find(|field| field.name == "status")
        .expect("status");
    declared.extensible = true;
    installer
        .install_plugin_objects(&extensible, context())
        .await
        .expect("upgrade to an extensible status");
    let (ticket, _) = admin.describe(TICKET).await.expect("describe ticket");
    let field = ticket.field(STATUS).expect("status").clone();
    assert!(field.extensible);

    // Values come after the plugin's, and the engine marks them, whatever
    // the caller sends.
    let mut sneaky = option("custom:waiting", "Waiting");
    sneaky.workspace = false;
    let mut proposed = field.options.clone();
    proposed.extend([sneaky, option("custom:later", "Later")]);
    let field = admin
        .update_field(TICKET, STATUS, values(field.version, proposed), context())
        .await
        .expect("the workspace adds its values");
    assert_eq!(
        status(&admin).await.1,
        vec![
            row("open", "Open", true, false),
            row("done", "Done", true, false),
            row("custom:waiting", "Waiting", true, true),
            row("custom:later", "Later", true, true),
        ]
    );

    // The plugin's values keep their place, labels and settings.
    let plugin_first = |change: &dyn Fn(&mut Vec<PicklistOption>)| {
        let mut options = field.options.clone();
        change(&mut options);
        values(field.version, options)
    };
    for (what, change) in [
        (
            "relabel the plugin's value",
            plugin_first(&|options| options[0].label = "New".into()),
        ),
        (
            "remove the plugin's value",
            plugin_first(&|options| {
                options.remove(1);
            }),
        ),
        (
            "reorder the plugin's values",
            plugin_first(&|options| options.swap(0, 1)),
        ),
        (
            "put a workspace value first",
            plugin_first(&|options| options.swap(1, 2)),
        ),
        (
            "make a workspace value the default",
            plugin_first(&|options| {
                options[0].default = false;
                options[3].default = true;
            }),
        ),
        (
            "repeat a value, ignoring case",
            plugin_first(&|options| options[3].value = "custom:WAITING".into()),
        ),
        // The workspace's values are named apart from any the plugin may
        // declare later, so an upgrade never meets one of them.
        (
            "name a value without the workspace's prefix",
            plugin_first(&|options| options[3].value = "someday".into()),
        ),
    ] {
        assert!(
            invalid(admin.update_field(TICKET, STATUS, change, context()).await)
                .contains(&"objects.options_invalid"),
            "{what}"
        );
    }
    // Only the values: anything else about the field stays the plugin's.
    let mut relabel = plugin_first(&|_| {});
    relabel.label = Some("State".into());
    assert!(matches!(
        admin.update_field(TICKET, STATUS, relabel, context()).await,
        Err(ObjectError::Conflict(code)) if code == PLUGIN_OWNED
    ));

    // A member who may customise the object changes them too, and may
    // deactivate the plugin's values, relabel, reorder and remove the
    // workspace's own.
    let role = Uuid::now_v7();
    admin
        .set_object_permission(
            TICKET,
            role,
            AccessFlags {
                read: true,
                customise: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant customise");
    let customiser = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    let stranger = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));
    let changed = plugin_first(&|options| {
        options[1].active = false;
        options.swap(2, 3);
        options[2].label = "Some day".into();
        options.pop();
    });
    assert!(matches!(
        stranger
            .update_field(TICKET, STATUS, changed.clone(), context())
            .await,
        Err(ObjectError::PermissionDenied | ObjectError::NotFound)
    ));
    customiser
        .update_field(TICKET, STATUS, changed, context())
        .await
        .expect("a customiser changes the values");
    assert_eq!(
        status(&admin).await.1,
        vec![
            row("open", "Open", true, false),
            row("done", "Done", false, false),
            row("custom:later", "Some day", true, true),
        ]
    );

    // Records take the workspace's values.
    admin
        .create_record(
            TICKET,
            &body(json!({"name": "Paint the hall", STATUS: "custom:later"})),
            context(),
        )
        .await
        .expect("a ticket with a workspace value");

    // --- An upgrade keeps the workspace's choices ---------------------------
    let (version, _) = status(&admin).await;
    let field = admin
        .describe(TICKET)
        .await
        .expect("describe ticket")
        .0
        .field(STATUS)
        .expect("status")
        .clone();
    let mut proposed = field.options.clone();
    proposed.push(option("custom:blocked", "Held up"));
    admin
        .update_field(TICKET, STATUS, values(version, proposed), context())
        .await
        .expect("another workspace value");
    let mut upgrade = extensible.clone();
    upgrade.version = "0.3.0".parse().expect("version");
    let declared = upgrade.objects[1]
        .fields
        .iter_mut()
        .find(|field| field.name == "status")
        .expect("status");
    declared.options.push(ObjectFieldOption {
        value: "blocked".into(),
        label: "Blocked".into(),
        default: false,
        outcome: Default::default(),
        weight: None,
    });
    declared.options.push(ObjectFieldOption {
        value: "review".into(),
        label: "In review".into(),
        default: false,
        outcome: Default::default(),
        weight: None,
    });
    installer
        .install_plugin_objects(&upgrade, context())
        .await
        .expect("upgrade");
    // The plugin's new values come first, `done` stays deactivated and the
    // workspace's own values stay as they were, even one the plugin now
    // declares under the same name without the prefix.
    assert_eq!(
        status(&admin).await.1,
        vec![
            row("open", "Open", true, false),
            row("done", "Done", false, false),
            row("blocked", "Blocked", true, false),
            row("review", "In review", true, false),
            row("custom:later", "Some day", true, true),
            row("custom:blocked", "Held up", true, true),
        ]
    );

    // --- The plugin closes it again: the values stay, the workspace's
    // changes stop -------------------------------------------------------------
    let mut closed = upgrade.clone();
    closed.version = "0.4.0".parse().expect("version");
    for field in &mut closed.objects[1].fields {
        field.extensible = false;
    }
    installer
        .install_plugin_objects(&closed, context())
        .await
        .expect("upgrade to a closed status");
    let (version, rows) = status(&admin).await;
    assert!(rows.contains(&row("custom:later", "Some day", true, true)));
    let field = admin
        .describe(TICKET)
        .await
        .expect("describe ticket")
        .0
        .field(STATUS)
        .expect("status")
        .clone();
    assert!(!field.extensible);
    assert!(matches!(
        admin
            .update_field(TICKET, STATUS, values(version, field.options.clone()), context())
            .await,
        Err(ObjectError::Conflict(code)) if code == PLUGIN_OWNED
    ));

    // --- A workspace's own picklist has no values marked --------------------
    admin
        .create_object(object("site", "Site"), context())
        .await
        .expect("site");
    let mut marked = option("home", "Home");
    marked.workspace = true;
    let mut kind = new_field("kind", FieldType::Picklist);
    kind.options = vec![marked.clone()];
    let kind = admin
        .create_field("custom:site", kind, context())
        .await
        .expect("kind");
    assert!(!kind.extensible);
    assert!(kind.options.iter().all(|option| !option.workspace));
    let mut business = option("business", "Business");
    business.workspace = true;
    let kind = admin
        .update_field(
            "custom:site",
            "custom:kind",
            values(kind.version, vec![marked, business]),
            context(),
        )
        .await
        .expect("more kinds");
    assert!(kind.options.iter().all(|option| !option.workspace));
}
