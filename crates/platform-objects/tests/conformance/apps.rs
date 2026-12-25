//! Apps on every backend (ADR 0041 §6): the Sales app resolved for each
//! member, with only what they can read, and not at all for a member who
//! can read none of it; labels are the objects' and reports' own; the
//! plugin's apps go with it when it is disabled; and dependency items the
//! workspace lacks are reported when it is enabled. With several plugins,
//! the apps come in the order their manifests ask for, and an app lists
//! another plugin's objects only while the member can read them.

use super::contacts::contacts;
use super::field_service::field_service;
use super::sales::sales;
use super::{caller, context, object, service, ADMIN_PERMISSIONS};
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

const FIELD_SERVICE: &str = "platform.fieldservice";
const CONTACTS: &str = "platform.contacts";
const PERSON: &str = "platform.contacts:person";
const ORGANISATION: &str = "platform.contacts:organisation";

fn app_ids(apps: &[ResolvedApp]) -> Vec<&str> {
    apps.iter().map(|app| app.id.as_str()).collect()
}

/// Which app comes first when several plugins declare one, and an app's
/// items of a plugin it does not need (ADR 0041 §6).
pub async fn several_plugins(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin_id = Uuid::now_v7();
    let admin = service(&store, caller(tenant, admin_id, &ADMIN_PERMISSIONS, &[]));
    let installer = |plugin: &str| {
        service(
            &store,
            ObjectCaller::plugin_installer(tenant, admin_id, plugin),
        )
    };
    let (sales, jobs, contacts) = (sales(), field_service(), contacts());
    for manifest in [&sales, &jobs] {
        let engine = installer(&manifest.id);
        engine
            .install_plugin_objects(manifest, context())
            .await
            .expect("install");
        engine
            .resume_plugin_objects(&manifest.id, context())
            .await
            .expect("resume");
    }
    let every_plugin = [&sales, &contacts, &jobs];

    // --- The apps' order, whatever order the host names the plugins in ------
    let office_role = Uuid::now_v7();
    for object in [
        LEAD,
        "platform.fieldservice:request",
        "platform.fieldservice:job",
        "platform.fieldservice:visit",
    ] {
        admin
            .set_object_permission(object, office_role, reading(), context())
            .await
            .expect("grant");
    }
    let office = service(&store, caller(tenant, Uuid::now_v7(), &[], &[office_role]));
    for plugins in [[&sales, &jobs], [&jobs, &sales]] {
        assert_eq!(
            app_ids(&office.resolve_apps(&plugins, true).await.expect("apps")),
            ["platform.fieldservice:jobs", "platform.sales:sales"],
            "the app that names an order comes before one that names none"
        );
    }
    // Lowest first; the same order, or none, by plugin id, then as declared.
    let mut ordered = (sales.clone(), jobs.clone());
    ordered.0.apps[0].order = Some(1);
    ordered.1.apps[0].order = Some(2);
    for (sales_order, jobs_order, first) in [
        (Some(1), Some(2), "platform.sales:sales"),
        (Some(2), Some(1), "platform.fieldservice:jobs"),
        (Some(5), Some(5), "platform.fieldservice:jobs"),
        (Some(1000), None, "platform.sales:sales"),
        (None, None, "platform.fieldservice:jobs"),
    ] {
        ordered.0.apps[0].order = sales_order;
        ordered.1.apps[0].order = jobs_order;
        for plugins in [[&ordered.0, &ordered.1], [&ordered.1, &ordered.0]] {
            let apps = office.resolve_apps(&plugins, true).await.expect("apps");
            assert_eq!(app_ids(&apps)[0], first, "{sales_order:?} {jobs_order:?}");
        }
    }
    let mut two = sales.clone();
    let mut second = two.apps[0].clone();
    second.name = "another".into();
    two.apps.push(second);
    assert_eq!(
        app_ids(&office.resolve_apps(&[&two], true).await.expect("apps")),
        ["platform.sales:sales", "platform.sales:another"],
        "a plugin's own apps keep the order it declares them in"
    );

    // --- Contacts' items in the Jobs app, without needing Contacts -----------
    let jobs_items = |apps: Vec<ResolvedApp>| -> Vec<String> {
        apps.into_iter()
            .filter(|app| app.id == "platform.fieldservice:jobs")
            .flat_map(|app| app.items.into_iter().map(|item| item.id))
            .collect()
    };
    let own = [
        "objects.platform.fieldservice:request",
        "objects.platform.fieldservice:job",
        "objects.platform.fieldservice:visit",
        "objects.platform.fieldservice:visit.calendar",
    ];
    let person = format!("objects.{PERSON}");
    let organisation = format!("objects.{ORGANISATION}");
    let unresolved = |issues: Vec<PluginAppIssue>| -> Vec<String> {
        issues.into_iter().map(|issue| issue.item).collect()
    };
    let checks = installer(FIELD_SERVICE);
    // Contacts is not in the workspace: not shown, and nothing to report,
    // because the plugin only asks for it when it is there.
    let absent = checks.check_plugin_apps(&jobs).await.expect("check");
    assert!(unresolved(absent).is_empty());
    let mut required = jobs.clone();
    let contacts_dependency = required
        .optional_dependencies
        .remove(CONTACTS)
        .expect("an optional dependency");
    required
        .dependencies
        .insert(CONTACTS.into(), contacts_dependency);
    let absent = checks.check_plugin_apps(&required).await.expect("check");
    assert_eq!(unresolved(absent), [PERSON, ORGANISATION]);
    let resolved = admin.resolve_apps(&every_plugin, true).await.expect("apps");
    assert_eq!(jobs_items(resolved), own);
    // Installed but still asleep, as before a workspace's cutover (ADR 0035).
    let engine = installer(CONTACTS);
    engine
        .install_plugin_objects(&contacts, context())
        .await
        .expect("install Contacts");
    engine
        .resume_plugin_objects(CONTACTS, context())
        .await
        .expect("resume Contacts");
    let resolved = admin.resolve_apps(&every_plugin, true).await.expect("apps");
    assert_eq!(jobs_items(resolved), own);
    engine
        .wake_plugin_objects(CONTACTS, &[PERSON, ORGANISATION], context())
        .await
        .expect("wake");
    // In service, it is expected to have what the app names.
    let mut mistaken = jobs.clone();
    mistaken.apps[0].items.push(
        serde_json::from_value(json!({"object": "platform.contacts:household"})).expect("item"),
    );
    let missing = checks.check_plugin_apps(&mistaken).await.expect("check");
    assert_eq!(unresolved(missing), ["platform.contacts:household"]);
    // In service, but not for a member who may not read them.
    let resolved = office
        .resolve_apps(&every_plugin, true)
        .await
        .expect("apps");
    assert_eq!(jobs_items(resolved), own);
    // A member who may read people only is offered them only.
    admin
        .set_object_permission(PERSON, office_role, reading(), context())
        .await
        .expect("grant");
    let resolved = office
        .resolve_apps(&every_plugin, true)
        .await
        .expect("apps");
    assert_eq!(
        jobs_items(resolved),
        [&own[..], &[person.as_str()]].concat(),
        "after the app's own"
    );
    let people_role = Uuid::now_v7();
    for (object, role) in [
        (ORGANISATION, office_role),
        (PERSON, people_role),
        (ORGANISATION, people_role),
    ] {
        admin
            .set_object_permission(object, role, reading(), context())
            .await
            .expect("grant");
    }
    let resolved = office
        .resolve_apps(&every_plugin, true)
        .await
        .expect("apps");
    assert_eq!(
        jobs_items(resolved),
        [&own[..], &[person.as_str(), organisation.as_str()]].concat()
    );
    // Reading people alone does not offer the Jobs app: none of its own
    // objects is there to open.
    let people_only = service(&store, caller(tenant, Uuid::now_v7(), &[], &[people_role]));
    assert!(people_only
        .resolve_apps(&every_plugin, true)
        .await
        .expect("apps")
        .is_empty());
    // An app that lists none of its plugin's own is offered by what it has.
    let mut directory = jobs.clone();
    directory.apps[0].items.retain(|item| {
        item.object
            .as_deref()
            .is_some_and(|name| name.contains(':'))
    });
    directory.apps[0].cards.clear();
    assert_eq!(
        jobs_items(
            people_only
                .resolve_apps(&[&directory], true)
                .await
                .expect("apps")
        ),
        [person.as_str(), organisation.as_str()]
    );
    // Its plugin's own report counts only where the host serves reports.
    directory.apps[0]
        .items
        .push(serde_json::from_value(json!({"report": "unscheduled_jobs"})).expect("item"));
    for (reports, offered) in [
        (true, &[][..]),
        (false, &[person.as_str(), organisation.as_str()][..]),
    ] {
        let apps = people_only
            .resolve_apps(&[&directory], reports)
            .await
            .expect("apps");
        assert_eq!(jobs_items(apps), offered, "reports served: {reports}");
    }
    // An item shows an object only if the plugin it names owns it. The
    // workspace's own objects belong to no plugin.
    admin
        .create_object(object("kit", "Kit"), context())
        .await
        .expect("a workspace object");
    let mut borrowed = jobs.clone();
    borrowed.apps[0]
        .items
        .push(serde_json::from_value(json!({"object": "custom:kit"})).expect("item"));
    let readable = admin.list_objects().await.expect("objects");
    assert!(readable
        .iter()
        .any(|(object, access)| object.api_name == "custom:kit" && access.read));
    let resolved = admin.resolve_apps(&[&borrowed], true).await.expect("apps");
    assert!(!jobs_items(resolved).contains(&"objects.custom:kit".to_owned()));
    // Switched off, Contacts takes its items with it and the app stays.
    engine
        .suspend_plugin_objects(CONTACTS, context())
        .await
        .expect("suspend");
    let resolved = office
        .resolve_apps(&every_plugin, true)
        .await
        .expect("apps");
    assert_eq!(jobs_items(resolved), own);
}
