//! Plugins' labels in the member's language on every backend (ADR 0042 §4):
//! they arrive with an installation of the same version, are resolved in
//! the request's language wherever a label is given, never change an API
//! name or what is stored, are refused when a package's are not sound, are
//! the workspace's own rows, and go with the plugin.

use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::languages::Language;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const SALES: &str = "platform.sales";
const ACTIVITIES: &str = "platform.activities";
const LEAD: &str = "platform.sales:lead";
const OPPORTUNITY: &str = "platform.sales:opportunity";
const TASK: &str = "platform.activities:task";

fn sales() -> Manifest {
    let mut manifest = Manifest::parse_package(
        include_str!("../../../../plugins/sales/plugin.toml"),
        [(
            "pt",
            include_str!("../../../../plugins/sales/locales/pt.toml"),
        )],
    )
    .expect("Sales");
    for field in &mut manifest.objects[0].fields {
        field.extensible = field.name == "source";
    }
    manifest
}

fn activities() -> Manifest {
    Manifest::parse_package(
        include_str!("../../../../plugins/activities/plugin.toml"),
        [(
            "pt",
            include_str!("../../../../plugins/activities/locales/pt.toml"),
        )],
    )
    .expect("Activities")
}

fn change<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a change")
}

fn installer(store: &Arc<dyn ObjectStore>, tenant: Uuid, plugin: &str) -> ObjectService {
    service(
        store,
        ObjectCaller::plugin_installer(tenant, Uuid::now_v7(), plugin),
    )
}

async fn install(store: &Arc<dyn ObjectStore>, tenant: Uuid, manifest: &Manifest) {
    let engine = installer(store, tenant, &manifest.id);
    engine
        .install_plugin_objects(manifest, context())
        .await
        .expect("install");
    engine
        .resume_plugin_objects(&manifest.id, context())
        .await
        .expect("resume");
}

async fn plural(who: &ObjectService, object: &str) -> String {
    who.describe(object).await.expect("describe").0.plural_label
}

/// Returns how many times the workspace's translations changed.
pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) -> i64 {
    let mut permissions = ADMIN_PERMISSIONS.to_vec();
    permissions.push(REPORTS_MANAGE_PERMISSION);
    let admin = service(&store, caller(tenant, Uuid::now_v7(), &permissions, &[]));
    let pt = Language::exact("pt-PT").expect("shipped");
    let member = admin.clone().speaking(Some(pt));

    // --- An app from before translations, then the same version with them ---
    let mut before = sales();
    before.translations = Default::default();
    install(&store, tenant, &before).await;
    install(&store, other, &before).await;
    assert_eq!(plural(&member, LEAD).await, "Leads", "none yet: the source");
    install(&store, tenant, &sales()).await;
    assert_eq!(plural(&member, LEAD).await, "Potenciais clientes");
    // Another workspace has none of this one's.
    let elsewhere = service(&store, caller(other, Uuid::now_v7(), &permissions, &[]));
    assert_eq!(
        plural(&elsewhere.clone().speaking(Some(pt)), LEAD).await,
        "Leads"
    );
    // Installing the same again changes nothing.
    install(&store, tenant, &sales()).await;
    install(&store, tenant, &activities()).await;

    // --- Every request speaks its own language ------------------------------
    assert_eq!(plural(&admin, LEAD).await, "Leads");
    let (lead, _) = member.describe(LEAD).await.expect("lead");
    assert_eq!(lead.api_name, LEAD);
    assert_eq!(lead.label, "Potencial cliente");
    let status = lead.field("platform.sales:status").expect("status");
    assert_eq!(status.label, "Estado");
    let new = &status.options[0];
    assert_eq!((new.value.as_str(), new.label.as_str()), ("new", "Novo"));
    let labels: Vec<String> = member
        .list_objects()
        .await
        .expect("objects")
        .into_iter()
        .map(|(object, _)| object.label)
        .collect();
    assert_eq!(
        labels,
        ["Evento", "Oportunidade", "Potencial cliente", "Tarefa"],
        "in the order of the labels shown"
    );
    let manifest = sales();
    let apps = member.resolve_apps(&[&manifest], true).await.expect("apps");
    assert_eq!(apps[0].label, "Vendas");
    assert_eq!(apps[0].items[0].label, "Potenciais clientes");
    assert!(apps[0]
        .cards
        .iter()
        .any(|card| card.label == "As minhas oportunidades em aberto"));

    // --- A problem names the field as the member sees it --------------------
    let refused = member
        .create_record(OPPORTUNITY, &body(json!({"name": "Boiler"})), context())
        .await
        .expect_err("the stage and close date are missing");
    assert!(!codes(&refused).is_empty());
    let ObjectError::Validation(issues) = &refused else {
        panic!("{refused:?}");
    };
    assert!(
        issues
            .iter()
            .any(|issue| issue.detail.contains("Data de fecho")),
        "{issues:?}"
    );

    // --- A member without access learns no name ----------------------------
    let outsider = service(&store, caller(tenant, Uuid::now_v7(), &[], &[])).speaking(Some(pt));
    assert!(outsider.list_objects().await.expect("objects").is_empty());
    assert!(matches!(
        outsider.describe(LEAD).await,
        Err(ObjectError::NotFound)
    ));

    // --- A store writes no definition from a transaction that speaks -------
    let mut tx = store.begin(tenant).await.expect("begin");
    tx.speak(Some(pt));
    let mut shown = tx
        .object_by_api_name(LEAD)
        .await
        .expect("read")
        .expect("lead");
    assert_eq!(shown.label, "Potencial cliente");
    let version = shown.version;
    let field = shown.fields[0].clone();
    let action = tx
        .quick_actions(shown.id)
        .await
        .expect("actions")
        .into_iter()
        .next();
    shown.version += 1;
    let refused = |result: Result<(), ObjectError>, what: &str| {
        assert!(matches!(result, Err(ObjectError::Invariant)), "{what}");
    };
    refused(tx.insert_object(&shown).await, "insert object");
    refused(
        tx.update_object(&shown, version).await.map(drop),
        "update object",
    );
    refused(tx.insert_field(&field).await, "insert field");
    refused(
        tx.update_field(&field, field.version).await.map(drop),
        "update field",
    );
    if let Some(action) = action {
        refused(tx.insert_quick_action(&action).await, "insert action");
        refused(
            tx.update_quick_action(&action, action.version)
                .await
                .map(drop),
            "update action",
        );
    }
    drop(tx);

    // --- A form shown in Portuguese writes no Portuguese over the source ----
    let source = lead.field("platform.sales:source").expect("source").clone();
    let mut options: Vec<Value> = source.options.iter().map(|option| json!(option)).collect();
    options.push(json!({"value": "custom:fair", "label": "Feira", "active": true}));
    let updated = member
        .update_field(
            LEAD,
            &source.api_name,
            change(json!({"expected_version": source.version, "options": options})),
            context(),
        )
        .await
        .expect("a value added in Portuguese");
    assert_eq!(updated.options[1].label, "Referral", "as it is stored");
    let shown = member.spoken_field(updated).await.expect("spoken");
    assert_eq!(shown.options[1].label, "Recomendação");
    assert_eq!(shown.options.last().expect("own").label, "Feira");

    let (task, _) = admin.describe(TASK).await.expect("task");
    let related = task
        .field("platform.activities:related_to")
        .expect("related");
    admin
        .update_field(
            TASK,
            &related.api_name,
            change(json!({"expected_version": related.version, "reference_objects": [LEAD]})),
            context(),
        )
        .await
        .expect("tasks about leads");
    let call = |actions: Vec<QuickAction>| {
        actions
            .into_iter()
            .find(|action| action.name == "log_a_call")
            .expect("the related action's copy")
    };
    let copy = call(member.quick_actions(LEAD).await.expect("actions"));
    assert_eq!(copy.label, "Registar uma chamada");
    let kept = member
        .update_quick_action(
            LEAD,
            "log_a_call",
            change(json!({"expected_version": copy.version, "label": copy.label, "position": 7})),
            context(),
        )
        .await
        .expect("moved");
    assert_eq!((kept.label.as_str(), kept.position), ("Log a call", 7));
    member
        .update_quick_action(
            LEAD,
            "log_a_call",
            change(json!({"expected_version": kept.version, "label": "Ring them"})),
            context(),
        )
        .await
        .expect("relabelled");
    let copy = call(member.quick_actions(LEAD).await.expect("actions"));
    assert_eq!(copy.label, "Ring them", "the workspace's own label stands");

    // --- Reports, until the workspace renames them ---------------------------
    installer(&store, tenant, SALES)
        .put_plugin_reports(&manifest, context())
        .await
        .expect("reports");
    let named = |reports: Vec<Report>, name: &str| {
        reports
            .into_iter()
            .find(|report| report.name == name)
            .unwrap_or_else(|| panic!("no report {name}"))
    };
    let won = named(
        member.list_reports().await.expect("reports"),
        "Ganhas este ano",
    );
    let saved = member
        .update_report(
            won.id,
            change(json!({
                "expected_version": won.version, "name": won.name,
                "description": won.description,
            })),
            context(),
        )
        .await
        .expect("saved as shown");
    assert_eq!(saved.name, "Won this year");
    member
        .update_report(
            won.id,
            change(json!({"expected_version": saved.version, "name": "Our year"})),
            context(),
        )
        .await
        .expect("renamed");
    named(member.list_reports().await.expect("reports"), "Our year");

    // --- A manifest that skipped its package's checks is refused whole ------
    let mut tampered: Value = serde_json::to_value(sales()).expect("json");
    tampered["translations"]["pt"]["objects.lead.label"] = json!("Potencial\u{202e}cliente");
    let tampered: Manifest = serde_json::from_value(tampered).expect("reads");
    let refused = installer(&store, tenant, SALES)
        .install_plugin_objects(&tampered, context())
        .await
        .expect_err("refused");
    assert_eq!(codes(&refused), ["plugin.translation_invalid_text"]);
    assert_eq!(plural(&member, LEAD).await, "Potenciais clientes");

    // --- A new version replaces, an uninstall removes -----------------------
    let mut fewer: Value = serde_json::to_value(sales()).expect("json");
    fewer["version"] = json!("0.2.0");
    fewer["translations"]["pt"]
        .as_object_mut()
        .expect("texts")
        .remove("objects.lead.plural_label");
    let fewer: Manifest = serde_json::from_value(fewer).expect("reads");
    install(&store, tenant, &fewer).await;
    assert_eq!(plural(&member, LEAD).await, "Leads");
    assert!(matches!(
        admin.remove_plugin_translations(SALES, context()).await,
        Err(ObjectError::PermissionDenied)
    ));
    installer(&store, tenant, SALES)
        .remove_plugin_translations(SALES, context())
        .await
        .expect("removed");
    let (lead, _) = member.describe(LEAD).await.expect("lead");
    assert_eq!(lead.label, "Lead");
    let (task, _) = member.describe(TASK).await.expect("task");
    assert_eq!(task.label, "Tarefa", "another plugin's stay");
    installer(&store, tenant, ACTIVITIES)
        .remove_plugin_translations(ACTIVITIES, context())
        .await
        .expect("removed");
    // Sales' first, Activities', Sales' new version, and the two removals.
    5
}
