//! Members' own widgets on an app's Today on every backend (ADR 0048 §3-§5):
//! each member makes, sees, answers, changes and deletes only their own;
//! a widget is kept only when it plans for them and answered as them; one
//! they can no longer read is listed as unavailable and answers nothing;
//! and every change is audited.

use super::dashboard_cards::manifest;
use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

pub const APP: &str = "example.today:today";
const PLUGIN: &str = "example.today";
const VISIT: &str = "example.today:visit";
const SECRET: &str = "today.secret.read";

fn count(label: &str, query: &str) -> PutPersonalWidget {
    PutPersonalWidget {
        kind: WidgetKind::Count,
        label: label.to_owned(),
        query: query.to_owned(),
        fields: Vec::new(),
        compare: None,
    }
}

fn list(label: &str, query: &str, fields: &[&str]) -> PutPersonalWidget {
    PutPersonalWidget {
        kind: WidgetKind::List,
        label: label.to_owned(),
        query: query.to_owned(),
        fields: fields.iter().map(|field| (*field).to_owned()).collect(),
        compare: None,
    }
}

fn refused<T: std::fmt::Debug>(outcome: Result<T, ObjectError>, code: &str) {
    match outcome {
        Err(ObjectError::Validation(issues)) => {
            assert!(
                issues.iter().all(|issue| issue.code == code),
                "{code}: {issues:?}"
            );
        }
        other => panic!("expected {code}: {other:?}"),
    }
}

fn missing<T: std::fmt::Debug>(outcome: Result<T, ObjectError>) {
    assert!(
        matches!(outcome, Err(ObjectError::NotFound)),
        "expected missing: {outcome:?}"
    );
}

/// The member's own widgets as Today offers them: id and availability.
async fn offered(engine: &ObjectService, plugins: &[&Manifest]) -> Vec<(String, bool)> {
    engine
        .resolve_apps(plugins, false)
        .await
        .expect("apps")
        .iter()
        .flat_map(|app| app.cards.iter())
        .filter(|card| card.personal)
        .map(|card| (card.id.clone(), card.available))
        .collect()
}

/// Returns how many widgets were made, changed or deleted, each of which
/// left one audit entry and one event.
pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) -> i64 {
    let mut changes = 0;
    let admin_id = Uuid::now_v7();
    let admin = service(&store, caller(tenant, admin_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, admin_id, PLUGIN),
    );
    let manifest = manifest();
    let plugins: [&Manifest; 1] = [&manifest];
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let technician = Uuid::now_v7();
    admin
        .set_object_permission(
            VISIT,
            technician,
            AccessFlags {
                read: true,
                create: true,
                edit: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("technician");

    let ana_id = Uuid::now_v7();
    let ana = service(&store, caller(tenant, ana_id, &[], &[technician]));
    let ana_secret = service(&store, caller(tenant, ana_id, &[SECRET], &[technician]));
    let bob = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    for (engine, name) in [(&ana, "Ana's visit"), (&bob, "Bob's visit")] {
        engine
            .create_record(VISIT, &body(json!({"name": name})), context())
            .await
            .expect("visit");
    }

    // Nothing until a member makes one.
    assert!(offered(&ana, &plugins).await.is_empty());
    assert!(ana
        .personal_widgets(&plugins, APP)
        .await
        .expect("none")
        .is_empty());

    // The shape is checked before anything is planned.
    let every_visit = format!("SELECT COUNT() FROM {VISIT}");
    for bad in [
        count("  ", &every_visit),
        count("Visits", "not a query"),
        PutPersonalWidget {
            compare: Some(WidgetCompare {
                query: every_visit.clone(),
                label: "before".to_owned(),
            }),
            ..list("Visits", &format!("SELECT name FROM {VISIT}"), &[])
        },
        list(
            "Visits",
            &format!("SELECT name, owner, created_at, updated_at, created_by FROM {VISIT}"),
            &["owner", "created_at", "updated_at", "created_by"],
        ),
        PutPersonalWidget {
            fields: vec!["owner".to_owned()],
            ..count("Visits", &every_visit)
        },
    ] {
        refused(
            ana.create_personal_widget(&plugins, APP, bad, context())
                .await,
            PERSONAL_WIDGET_INVALID,
        );
    }

    // A widget whose query does not plan for its maker is not kept: a
    // field they cannot read, or a query its presentation cannot show.
    let secret_visits = format!("SELECT COUNT() FROM {VISIT} WHERE example.today:secret = 'x'");
    refused(
        ana.create_personal_widget(&plugins, APP, count("Secret", &secret_visits), context())
            .await,
        PERSONAL_WIDGET_UNUSABLE,
    );
    refused(
        ana.create_personal_widget(
            &plugins,
            APP,
            count("Names", &format!("SELECT name FROM {VISIT}")),
            context(),
        )
        .await,
        PERSONAL_WIDGET_UNUSABLE,
    );
    // An app the workspace does not have is missing.
    missing(
        ana.create_personal_widget(
            &plugins,
            "example.today:elsewhere",
            count("Visits", &every_visit),
            context(),
        )
        .await,
    );

    // Ana makes a count; it is answered as her, so sharing applies.
    let mine = ana
        .create_personal_widget(&plugins, APP, count(" My visits ", &every_visit), context())
        .await
        .expect("count");
    changes += 1;
    assert_eq!(mine.label, "My visits");
    assert_eq!(mine.app_id, APP);
    let answer = ana
        .answer_dashboard_card(&plugins, &mine.card_id(), false)
        .await
        .expect("answered");
    assert!(answer.card.personal);
    assert_eq!(answer.card.route.as_deref(), Some("/o/example.today:visit"));
    assert!(
        matches!(answer.body, CardBody::Count { count: 1, .. }),
        "{:?}",
        answer.body
    );

    // Only Ana sees, answers, changes or deletes it.
    assert_eq!(offered(&ana, &plugins).await, [(mine.card_id(), true)]);
    assert!(offered(&bob, &plugins).await.is_empty());
    assert!(bob
        .personal_widgets(&plugins, APP)
        .await
        .expect("bob's")
        .is_empty());
    missing(
        bob.answer_dashboard_card(&plugins, &mine.card_id(), false)
            .await,
    );
    missing(
        bob.update_personal_widget(
            &plugins,
            APP,
            mine.id,
            count("Mine now", &every_visit),
            context(),
        )
        .await,
    );
    missing(
        bob.delete_personal_widget(&plugins, APP, mine.id, context())
            .await,
    );

    // A list shows the fields it selects, of records the member can open.
    let names = ana
        .create_personal_widget(
            &plugins,
            APP,
            list(
                "Visit names",
                &format!("SELECT name, owner FROM {VISIT} ORDER BY name"),
                &["owner"],
            ),
            context(),
        )
        .await
        .expect("list");
    changes += 1;
    let answer = ana
        .answer_dashboard_card(&plugins, &names.card_id(), false)
        .await
        .expect("list answered");
    let CardBody::List { records, .. } = &answer.body else {
        panic!("a list: {:?}", answer.body);
    };
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].name, json!("Ana's visit"));
    assert_eq!(records[0].fields[0].key, "owner");

    // Changing one replaces it, whole, and keeps its id.
    let changed = ana
        .update_personal_widget(
            &plugins,
            APP,
            names.id,
            list(
                "Visits by name",
                &format!("SELECT name FROM {VISIT} ORDER BY name"),
                &[],
            ),
            context(),
        )
        .await
        .expect("changed");
    changes += 1;
    assert_eq!(changed.id, names.id);
    assert_eq!(
        changed.created_at.timestamp_micros(),
        names.created_at.timestamp_micros()
    );
    assert_eq!(
        ana.personal_widgets(&plugins, APP)
            .await
            .expect("listed")
            .iter()
            .map(|widget| widget.label.as_str())
            .collect::<Vec<_>>(),
        ["My visits", "Visits by name"]
    );
    // Not on another app of the workspace's.
    missing(
        ana.update_personal_widget(
            &plugins,
            "example.today:elsewhere",
            names.id,
            count("Visits", &every_visit),
            context(),
        )
        .await,
    );

    // A widget its maker can no longer read is listed as unavailable, so
    // they can delete it, and answers nothing.
    let secret = ana_secret
        .create_personal_widget(&plugins, APP, count("Secret", &secret_visits), context())
        .await
        .expect("secret, while she may read it");
    changes += 1;
    assert!(offered(&ana_secret, &plugins)
        .await
        .contains(&(secret.card_id(), true)));
    assert!(offered(&ana, &plugins)
        .await
        .contains(&(secret.card_id(), false)));
    missing(
        ana.answer_dashboard_card(&plugins, &secret.card_id(), false)
            .await,
    );
    refused(
        ana.update_personal_widget(
            &plugins,
            APP,
            secret.id,
            count("Secret still", &secret_visits),
            context(),
        )
        .await,
        PERSONAL_WIDGET_UNUSABLE,
    );
    ana.delete_personal_widget(&plugins, APP, secret.id, context())
        .await
        .expect("deleted");
    changes += 1;
    missing(
        ana.delete_personal_widget(&plugins, APP, secret.id, context())
            .await,
    );

    // A plugin installer makes none.
    assert!(matches!(
        installer
            .create_personal_widget(&plugins, APP, count("Visits", &every_visit), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));

    // At most 30 a member on one app; Bob's own are counted apart.
    for n in 2..MAX_PERSONAL_WIDGETS {
        ana.create_personal_widget(
            &plugins,
            APP,
            count(&format!("Visits {n}"), &every_visit),
            context(),
        )
        .await
        .expect("under the limit");
        changes += 1;
    }
    assert!(matches!(
        ana.create_personal_widget(
            &plugins,
            APP,
            count("One too many", &every_visit),
            context()
        )
        .await,
        Err(ObjectError::Conflict("dashboards.widgets_limit_reached"))
    ));
    bob.create_personal_widget(&plugins, APP, count("Bob's", &every_visit), context())
        .await
        .expect("bob's own");
    changes += 1;
    changes
}
