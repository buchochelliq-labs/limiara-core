//! Plugins' labels in the member's language on every backend (ADR 0042 §4):
//! they arrive with an installation of the same version, are resolved in
//! the request's language wherever a label is given, never change an API
//! name or what is stored, are refused when a package's are not sound, are
//! the workspace's own rows, and go with the plugin.

use super::sample_plugin::{deliveries, DELIVERY, PLUGIN, RECIPIENT};
use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::languages::Language;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const ACTIVITIES: &str = "platform.activities";
const TASK: &str = "platform.activities:task";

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
    let mut before = deliveries();
    before.translations = Default::default();
    install(&store, tenant, &before).await;
    install(&store, other, &before).await;
    assert_eq!(
        plural(&member, RECIPIENT).await,
        "Recipients",
        "none yet: the source"
    );
    install(&store, tenant, &deliveries()).await;
    assert_eq!(plural(&member, RECIPIENT).await, "Destinatários");
    // Another workspace has none of this one's.
    let elsewhere = service(&store, caller(other, Uuid::now_v7(), &permissions, &[]));
    assert_eq!(
        plural(&elsewhere.clone().speaking(Some(pt)), RECIPIENT).await,
        "Recipients"
    );
    // Installing the same again changes nothing.
    install(&store, tenant, &deliveries()).await;
    install(&store, tenant, &activities()).await;

    // --- Every request speaks its own language ------------------------------
    assert_eq!(plural(&admin, RECIPIENT).await, "Recipients");
    let (recipient, _) = member.describe(RECIPIENT).await.expect("recipient");
    assert_eq!(recipient.api_name, RECIPIENT);
    assert_eq!(recipient.label, "Destinatário");
    let (delivery, _) = member.describe(DELIVERY).await.expect("delivery");
    let status = delivery.field("example.deliveries:status").expect("status");
    assert_eq!(status.label, "Estado");
    let planned = &status.options[0];
    assert_eq!(
        (planned.value.as_str(), planned.label.as_str()),
        ("planned", "Prevista")
    );
    let labels: Vec<String> = member
        .list_objects()
        .await
        .expect("objects")
        .into_iter()
        .map(|(object, _)| object.label)
        .collect();
    assert_eq!(
        labels,
        [
            "Destinatário",
            "Entrega",
            "Evento",
            "Seguimento",
            "Tarefa",
            "Volume"
        ],
        "in the order of the labels shown"
    );
    let manifest = deliveries();
    let apps = member.resolve_apps(&[&manifest], true).await.expect("apps");
    assert_eq!(apps[0].label, "Entregas do bairro");
    assert_eq!(apps[0].items[0].label, "Destinatários");
    assert!(apps[0]
        .cards
        .iter()
        .any(|card| card.label == "Entregas de hoje"));

    // --- A problem names the field as the member sees it --------------------
    let refused = member
        .create_record(DELIVERY, &body(json!({"name": "Books"})), context())
        .await
        .expect_err("when it is due is missing");
    assert!(!codes(&refused).is_empty());
    let ObjectError::Validation(issues) = &refused else {
        panic!("{refused:?}");
    };
    assert!(
        issues
            .iter()
            .any(|issue| issue.detail.contains("Prevista para")),
        "{issues:?}"
    );

    // --- A member without access learns no name ----------------------------
    let outsider = service(&store, caller(tenant, Uuid::now_v7(), &[], &[])).speaking(Some(pt));
    assert!(outsider.list_objects().await.expect("objects").is_empty());
    assert!(matches!(
        outsider.describe(RECIPIENT).await,
        Err(ObjectError::NotFound)
    ));

    // --- A store writes no definition from a transaction that speaks -------
    let mut tx = store.begin(tenant).await.expect("begin");
    tx.speak(Some(pt));
    let mut shown = tx
        .object_by_api_name(RECIPIENT)
        .await
        .expect("read")
        .expect("recipient");
    assert_eq!(shown.label, "Destinatário");
    let version = shown.version;
    let field = shown.fields[0].clone();
    let mut actions = tx.quick_actions(delivery.id).await.expect("actions");
    let action = actions.pop().expect("arrive");
    assert_eq!(action.label, "Cheguei");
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
    refused(tx.insert_quick_action(&action).await, "insert action");
    refused(
        tx.update_quick_action(&action, action.version)
            .await
            .map(drop),
        "update action",
    );
    drop(tx);

    // --- A form shown in Portuguese writes no Portuguese over the source ----
    let source = recipient
        .field("example.deliveries:source")
        .expect("source")
        .clone();
    let mut options: Vec<Value> = source.options.iter().map(|option| json!(option)).collect();
    options.push(json!({"value": "custom:fair", "label": "Feira", "active": true}));
    let updated = member
        .update_field(
            RECIPIENT,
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
            change(json!({"expected_version": related.version, "reference_objects": [RECIPIENT]})),
            context(),
        )
        .await
        .expect("tasks about recipients");
    let call = |actions: Vec<QuickAction>| {
        actions
            .into_iter()
            .find(|action| action.name == "log_a_call")
            .expect("the related action's copy")
    };
    let copy = call(member.quick_actions(RECIPIENT).await.expect("actions"));
    assert_eq!(copy.label, "Registar uma chamada");
    let kept = member
        .update_quick_action(
            RECIPIENT,
            "log_a_call",
            change(json!({"expected_version": copy.version, "label": copy.label, "position": 7})),
            context(),
        )
        .await
        .expect("moved");
    assert_eq!((kept.label.as_str(), kept.position), ("Log a call", 7));
    member
        .update_quick_action(
            RECIPIENT,
            "log_a_call",
            change(json!({"expected_version": kept.version, "label": "Ring them"})),
            context(),
        )
        .await
        .expect("relabelled");
    let copy = call(member.quick_actions(RECIPIENT).await.expect("actions"));
    assert_eq!(copy.label, "Ring them", "the workspace's own label stands");

    // --- Reports, until the workspace renames them ---------------------------
    installer(&store, tenant, PLUGIN)
        .put_plugin_reports(&manifest, context())
        .await
        .expect("reports");
    let named = |reports: Vec<Report>, name: &str| {
        reports
            .into_iter()
            .find(|report| report.name == name)
            .unwrap_or_else(|| panic!("no report {name}"))
    };
    let made = named(
        member.list_reports().await.expect("reports"),
        "Entregues este ano",
    );
    let saved = member
        .update_report(
            made.id,
            change(json!({
                "expected_version": made.version, "name": made.name,
                "description": made.description,
            })),
            context(),
        )
        .await
        .expect("saved as shown");
    assert_eq!(saved.name, "Delivered this year");
    member
        .update_report(
            made.id,
            change(json!({"expected_version": saved.version, "name": "Our year"})),
            context(),
        )
        .await
        .expect("renamed");
    named(member.list_reports().await.expect("reports"), "Our year");

    // --- A manifest that skipped its package's checks is refused whole ------
    let mut tampered: Value = serde_json::to_value(deliveries()).expect("json");
    tampered["translations"]["pt"]["objects.recipient.label"] = json!("Destina\u{202e}tário");
    let tampered: Manifest = serde_json::from_value(tampered).expect("reads");
    let refused = installer(&store, tenant, PLUGIN)
        .install_plugin_objects(&tampered, context())
        .await
        .expect_err("refused");
    assert_eq!(codes(&refused), ["plugin.translation_invalid_text"]);
    assert_eq!(plural(&member, RECIPIENT).await, "Destinatários");

    // --- A new version replaces, an uninstall removes -----------------------
    let mut fewer: Value = serde_json::to_value(deliveries()).expect("json");
    fewer["version"] = json!("0.2.0");
    fewer["translations"]["pt"]
        .as_object_mut()
        .expect("texts")
        .remove("objects.recipient.plural_label");
    let fewer: Manifest = serde_json::from_value(fewer).expect("reads");
    install(&store, tenant, &fewer).await;
    assert_eq!(plural(&member, RECIPIENT).await, "Recipients");
    assert!(matches!(
        admin.remove_plugin_translations(PLUGIN, context()).await,
        Err(ObjectError::PermissionDenied)
    ));
    installer(&store, tenant, PLUGIN)
        .remove_plugin_translations(PLUGIN, context())
        .await
        .expect("removed");
    let (recipient, _) = member.describe(RECIPIENT).await.expect("recipient");
    assert_eq!(recipient.label, "Recipient");
    let (task, _) = member.describe(TASK).await.expect("task");
    assert_eq!(task.label, "Tarefa", "another plugin's stay");
    installer(&store, tenant, ACTIVITIES)
        .remove_plugin_translations(ACTIVITIES, context())
        .await
        .expect("removed");
    // The sample plugin's first, Activities', its new version, and the two
    // removals.
    5
}
