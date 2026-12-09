//! Apps on every backend (ADR 0041 §6): the Sales app resolved for each
//! member, with only what they can read, and not at all for a member who
//! can read none of it; labels are the objects' and reports' own; the
//! plugin's apps go with it when it is disabled; and dependency items the
//! workspace lacks are reported when it is enabled.

use super::sales::sales;
use super::{caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.sales";
const LEAD: &str = "platform.sales:lead";
const OPPORTUNITY: &str = "platform.sales:opportunity";

fn reading() -> AccessFlags {
    AccessFlags {
        read: true,
        ..AccessFlags::default()
    }
}

fn ids(apps: &[ResolvedApp]) -> Vec<Vec<String>> {
    apps.iter()
        .map(|app| app.items.iter().map(|item| item.id.clone()).collect())
        .collect()
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin_id = Uuid::now_v7();
    let admin = service(&store, caller(tenant, admin_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, admin_id, PLUGIN),
    );
    let manifest = sales();
    let plugins: [&Manifest; 1] = [&manifest];

    // Installed but not yet in service: no app, even for an administrator.
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    assert!(admin
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    installer
        .put_plugin_reports(&manifest, context())
        .await
        .expect("reports");
    assert!(installer
        .check_plugin_apps(&manifest)
        .await
        .expect("check")
        .is_empty());
    assert!(matches!(
        admin.check_plugin_apps(&manifest).await,
        Err(ObjectError::PermissionDenied)
    ));

    let leads_role = Uuid::now_v7();
    let sales_role = Uuid::now_v7();
    admin
        .set_object_permission(LEAD, leads_role, reading(), context())
        .await
        .expect("leads");
    for object in [LEAD, OPPORTUNITY] {
        admin
            .set_object_permission(object, sales_role, reading(), context())
            .await
            .expect("sales");
    }
    let everything = service(&store, caller(tenant, Uuid::now_v7(), &[], &[sales_role]));
    let leads_only = service(&store, caller(tenant, Uuid::now_v7(), &[], &[leads_role]));
    let nothing = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));

    // --- A member who reads everything sees every item, in order -----------
    let apps = everything.resolve_apps(&plugins, true).await.expect("apps");
    assert_eq!(apps.len(), 1);
    let app = &apps[0];
    assert_eq!(
        (app.id.as_str(), app.label.as_str(), app.icon.as_str()),
        ("platform.sales:sales", "Sales", "sales")
    );
    assert_eq!(
        ids(&apps),
        [[
            "objects.platform.sales:lead",
            "objects.platform.sales:opportunity",
            "objects.platform.sales:opportunity.board",
            "reports.platform.sales:open_pipeline_by_stage",
            "reports",
        ]]
    );
    assert_eq!(app.items[0].route, "/o/platform.sales:lead");
    // Labels come from the definitions as they are now, not the manifest.
    assert_eq!(app.items[0].label, "Leads");
    assert_eq!(
        app.items[2].route,
        "/o/platform.sales:opportunity?view=board"
    );
    assert_eq!(app.items[2].view, Some("board"));
    assert!(app.items[3].route.starts_with("/reports/"));
    assert_eq!(app.items[3].label, "Open pipeline by stage");
    let value = serde_json::to_value(app).expect("json");
    assert_eq!(value["items"][0]["kind"], json!("object"));
    assert_eq!(value["items"][4]["kind"], json!("reports"));

    // Its Today cards (ADR 0041 §5), each usable by this member, in order.
    let cards: Vec<&str> = app.cards.iter().map(|card| card.id.as_str()).collect();
    assert_eq!(
        cards,
        [
            "platform.sales:my_open_opportunities",
            "platform.sales:new_leads_this_week",
            "platform.sales:open_pipeline",
        ]
    );
    assert_eq!(
        app.cards[0].route.as_deref(),
        Some("/o/platform.sales:opportunity?view=board")
    );
    assert_eq!(
        app.cards[1].route.as_deref(),
        Some("/o/platform.sales:lead")
    );
    for card in &cards {
        everything
            .answer_dashboard_card(&plugins, card, true)
            .await
            .unwrap_or_else(|error| panic!("{card}: {error:?}"));
    }
    assert_eq!(value["cards"][2]["presentation"], json!("report"));

    // --- Without read on opportunities, neither they nor their report show --
    let apps = leads_only.resolve_apps(&plugins, true).await.expect("apps");
    assert_eq!(
        ids(&apps),
        [["objects.platform.sales:lead", "reports"]],
        "only what the member reads"
    );
    assert_eq!(
        apps[0]
            .cards
            .iter()
            .map(|card| card.id.as_str())
            .collect::<Vec<_>>(),
        ["platform.sales:new_leads_this_week"],
        "only the cards over what the member reads"
    );

    // --- A member who reads nothing is not offered the app at all -----------
    assert!(nothing
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());

    // --- A host without reports offers neither reports nor their page -------
    let apps = everything
        .resolve_apps(&plugins, false)
        .await
        .expect("apps");
    assert_eq!(
        ids(&apps),
        [[
            "objects.platform.sales:lead",
            "objects.platform.sales:opportunity",
            "objects.platform.sales:opportunity.board",
        ]]
    );

    // --- An app naming a dependency's object the workspace lacks -------------
    let mut extended = sales();
    extended.dependencies.insert(
        "example.crm".into(),
        serde_json::from_value(json!({"version": ">=0.1.0"})).expect("dependency"),
    );
    extended.apps[0]
        .items
        .push(serde_json::from_value(json!({"object": "example.crm:account"})).expect("item"));
    extended.apps[0]
        .items
        .push(serde_json::from_value(json!({"report": "example.crm:accounts"})).expect("item"));
    let issues = installer.check_plugin_apps(&extended).await.expect("check");
    assert_eq!(
        issues
            .iter()
            .map(|issue| (issue.item.as_str(), issue.code))
            .collect::<Vec<_>>(),
        [
            ("example.crm:account", "apps.plugin_app_item_unresolved"),
            ("example.crm:accounts", "apps.plugin_app_item_unresolved"),
        ]
    );
    let apps = everything
        .resolve_apps(&[&extended], true)
        .await
        .expect("apps");
    assert_eq!(apps[0].items.len(), 5, "the missing items are left out");

    // --- Disabled with the plugin ------------------------------------------------
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspend");
    assert!(admin
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");

    // --- Plugins without apps contribute none ---------------------------------
    let mut bare = sales();
    bare.apps.clear();
    assert!(everything
        .resolve_apps(&[&bare], true)
        .await
        .expect("apps")
        .is_empty());
}
