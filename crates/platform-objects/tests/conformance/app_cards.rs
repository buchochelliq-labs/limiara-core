//! Workspace cards on every backend (ADR 0041 §5): members who manage
//! reports add saved reports shared with the workspace to an app's Today;
//! each member sees one only while they may run it, and every change is
//! audited.

use super::dashboard_cards::manifest;
use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "example.today";
const APP: &str = "example.today:today";
const VISIT: &str = "example.today:visit";
const NOTE: &str = "example.today:note";

fn report(name: &str, query: &str, visibility: ReportVisibility) -> CreateReport {
    CreateReport {
        name: name.to_owned(),
        description: None,
        query: query.to_owned(),
        chart: ReportChart::Table,
        label_column: None,
        value_column: None,
        visibility,
    }
}

fn card_id(report: Uuid) -> String {
    format!("@report:{report}")
}

/// The ids of the workspace cards the member is offered on the app.
async fn workspace_cards(engine: &ObjectService, plugins: &[&Manifest]) -> Vec<String> {
    engine
        .resolve_apps(plugins, true)
        .await
        .expect("apps")
        .iter()
        .flat_map(|app| app.cards.iter())
        .filter(|card| card.workspace)
        .map(|card| card.id.clone())
        .collect()
}

async fn missing(engine: &ObjectService, plugins: &[&Manifest], card: &str) {
    assert!(
        matches!(
            engine.answer_dashboard_card(plugins, card, true).await,
            Err(ObjectError::NotFound)
        ),
        "{card} is missing"
    );
}

fn names(answer: &CardAnswer) -> Vec<String> {
    let CardBody::Report { rows, .. } = &answer.body else {
        panic!("a report: {answer:?}")
    };
    let mut names: Vec<String> = rows
        .iter()
        .map(|row| row["name"].as_str().unwrap_or_default().to_owned())
        .collect();
    names.sort();
    names
}

/// Returns how many cards were added or removed, each of which left one
/// audit entry and one event.
pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) -> i64 {
    let mut changes = 0;
    let admin_id = Uuid::now_v7();
    let mut permissions = ADMIN_PERMISSIONS.to_vec();
    permissions.extend([REPORTS_MANAGE_PERMISSION, "today.secret.read"]);
    let admin = service(&store, caller(tenant, admin_id, &permissions, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, admin_id, PLUGIN),
    );
    // The plugin's "By status" card shows one report and links to another:
    // what it shows, not where it links, is the report it already shows.
    let mut manifest = manifest();
    manifest
        .dashboard_cards
        .iter_mut()
        .find(|card| card.name == "by_status")
        .expect("by_status")
        .target = Some(plugin_contract::CardTargetDecl {
        report: Some("every_note".to_owned()),
        ..Default::default()
    });
    let plugins: [&Manifest; 1] = [&manifest];
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    installer
        .put_plugin_reports(&manifest, context())
        .await
        .expect("reports");

    let technician = Uuid::now_v7();
    let note_reader = Uuid::now_v7();
    let working = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for object in [VISIT, NOTE] {
        admin
            .set_object_permission(object, technician, working, context())
            .await
            .expect("technician");
    }
    admin
        .set_object_permission(
            NOTE,
            note_reader,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("note reader");
    let ana = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let bob = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let dan = service(&store, caller(tenant, Uuid::now_v7(), &[], &[note_reader]));
    for (engine, name) in [(&ana, "Ana's visit"), (&bob, "Bob's visit")] {
        engine
            .create_record(VISIT, &body(json!({"name": name})), context())
            .await
            .expect("visit");
    }

    let visits = admin
        .create_report(
            report(
                "Every visit",
                &format!("SELECT name FROM {VISIT} ORDER BY name"),
                ReportVisibility::Workspace,
            ),
            context(),
        )
        .await
        .expect("visits");
    let secrets = admin
        .create_report(
            report(
                "Secret visits",
                &format!("SELECT name FROM {VISIT} WHERE example.today:secret = 'x'"),
                ReportVisibility::Workspace,
            ),
            context(),
        )
        .await
        .expect("secrets");
    let private = admin
        .create_report(
            report(
                "Mine only",
                &format!("SELECT name FROM {NOTE}"),
                ReportVisibility::Private,
            ),
            context(),
        )
        .await
        .expect("private");

    // --- Only members who manage reports add or remove cards ---------------
    assert!(matches!(
        ana.add_app_card(&plugins, APP, visits.id, context()).await,
        Err(ObjectError::PermissionDenied)
    ));
    // --- Only to an app a plugin of the workspace declares ------------------
    for app in ["example.today:nope", "example.other:today", "today", ""] {
        assert!(
            matches!(
                admin
                    .add_app_card(&plugins, app, visits.id, context())
                    .await,
                Err(ObjectError::NotFound)
            ),
            "{app}"
        );
    }
    // --- Only a report the member sees, shared with the workspace ----------
    assert!(matches!(
        admin
            .add_app_card(&plugins, APP, Uuid::now_v7(), context())
            .await,
        Err(ObjectError::NotFound)
    ));
    match admin
        .add_app_card(&plugins, APP, private.id, context())
        .await
    {
        Err(ObjectError::Validation(issues)) => {
            assert_eq!(issues[0].field, "report_id");
            assert_eq!(issues[0].code, "apps.card_report_private");
        }
        other => panic!("a private report is refused: {other:?}"),
    }

    // --- Added at the end, in order -----------------------------------------
    let added = admin
        .add_app_card(&plugins, APP, visits.id, context())
        .await
        .expect("visits card");
    changes += 1;
    assert_eq!((added.app_id.as_str(), added.position), (APP, 0));
    assert_eq!(added.added_by, Some(admin_id));
    assert_eq!(added.card_id(), card_id(visits.id));
    let added = admin
        .add_app_card(&plugins, APP, secrets.id, context())
        .await
        .expect("secrets card");
    changes += 1;
    assert_eq!(added.position, 1);
    assert!(matches!(
        admin
            .add_app_card(&plugins, APP, visits.id, context())
            .await,
        Err(ObjectError::Conflict("apps.card_exists"))
    ));

    // --- After the plugin's cards, and only those each member may run ------
    let apps = admin.resolve_apps(&plugins, true).await.expect("apps");
    let cards = &apps[0].cards;
    let first = cards
        .iter()
        .position(|card| card.workspace)
        .expect("a workspace card");
    assert!(cards[..first].iter().all(|card| !card.workspace));
    assert_eq!(
        cards[first..]
            .iter()
            .map(|card| (card.id.clone(), card.label.as_str(), card.presentation))
            .collect::<Vec<_>>(),
        [
            (card_id(visits.id), "Every visit", "report"),
            (card_id(secrets.id), "Secret visits", "report"),
        ]
    );
    assert_eq!(
        cards[first].route.clone(),
        Some(format!("/reports/{}", visits.id))
    );
    assert_eq!(cards[first].plugin, PLUGIN);
    let value = serde_json::to_value(&cards[first]).expect("json");
    assert_eq!(value["workspace"], json!(true));
    assert!(serde_json::to_value(&cards[0])
        .expect("json")
        .get("workspace")
        .is_none());

    // A field hidden from Ana leaves out the card that filters on it.
    assert_eq!(workspace_cards(&ana, &plugins).await, [card_id(visits.id)]);
    missing(&ana, &plugins, &card_id(secrets.id)).await;
    // Without read on visits, Dan has neither.
    assert!(workspace_cards(&dan, &plugins).await.is_empty());
    missing(&dan, &plugins, &card_id(visits.id)).await;

    // --- Run as the member: sharing applies --------------------------------
    let answer = ana
        .answer_dashboard_card(&plugins, &card_id(visits.id), true)
        .await
        .expect("ana's answer");
    assert!(answer.card.workspace);
    assert_eq!(names(&answer), ["Ana's visit"]);
    let answer = admin
        .answer_dashboard_card(&plugins, &card_id(visits.id), true)
        .await
        .expect("admin's answer");
    assert_eq!(names(&answer), ["Ana's visit", "Bob's visit"]);

    // --- A report on no app, or a malformed id, is missing ------------------
    let loose = admin
        .create_report(
            report(
                "Loose",
                &format!("SELECT name FROM {VISIT}"),
                ReportVisibility::Workspace,
            ),
            context(),
        )
        .await
        .expect("loose");
    missing(&ana, &plugins, &card_id(loose.id)).await;
    missing(&ana, &plugins, "@report:not-a-uuid").await;
    missing(&ana, &plugins, "@report:").await;
    // Not without the app's plugin, nor on a host without reports.
    missing(&ana, &[], &card_id(visits.id)).await;
    assert!(matches!(
        ana.answer_dashboard_card(&plugins, &card_id(visits.id), false)
            .await,
        Err(ObjectError::NotFound)
    ));
    assert!(ana
        .resolve_apps(&plugins, false)
        .await
        .expect("apps")
        .iter()
        .all(|app| app.cards.iter().all(|card| !card.workspace)));

    // --- Made private again, it leaves every Today until shared again ------
    let visits = admin
        .update_report(
            visits.id,
            UpdateReport {
                expected_version: visits.version,
                name: None,
                description: None,
                query: None,
                chart: None,
                label_column: None,
                value_column: None,
                visibility: Some(ReportVisibility::Private),
            },
            context(),
        )
        .await
        .expect("private");
    assert!(workspace_cards(&ana, &plugins).await.is_empty());
    assert_eq!(
        workspace_cards(&admin, &plugins).await,
        [card_id(secrets.id)],
        "not even for its owner"
    );
    missing(&admin, &plugins, &card_id(visits.id)).await;
    let visits = admin
        .update_report(
            visits.id,
            UpdateReport {
                expected_version: visits.version,
                name: None,
                description: None,
                query: None,
                chart: None,
                label_column: None,
                value_column: None,
                visibility: Some(ReportVisibility::Workspace),
            },
            context(),
        )
        .await
        .expect("shared");
    assert_eq!(workspace_cards(&ana, &plugins).await, [card_id(visits.id)]);

    // --- A report the plugin's cards already show is not shown twice ------
    let plugin_report = |name: &'static str| {
        let admin = &admin;
        async move {
            admin
                .list_reports()
                .await
                .expect("reports")
                .into_iter()
                .find(|report| report.plugin_report.as_deref() == Some(name))
                .expect("the plugin's report")
        }
    };
    let by_status = plugin_report("visits_by_status").await;
    let every_note = plugin_report("every_note").await;
    for report in [&by_status, &every_note] {
        admin
            .add_app_card(&plugins, APP, report.id, context())
            .await
            .expect("plugin report card");
        changes += 1;
    }
    // "By status" shows its report while linking to Every note: the
    // report it shows is left out, the one it links to is not.
    assert_eq!(
        workspace_cards(&ana, &plugins).await,
        [card_id(visits.id), card_id(every_note.id)]
    );

    // --- Removing takes it off; the report stays ---------------------------
    assert!(matches!(
        ana.remove_app_card(APP, secrets.id, context()).await,
        Err(ObjectError::PermissionDenied)
    ));
    admin
        .remove_app_card(APP, secrets.id, context())
        .await
        .expect("removed");
    changes += 1;
    assert!(matches!(
        admin.remove_app_card(APP, secrets.id, context()).await,
        Err(ObjectError::NotFound)
    ));
    assert!(admin.get_report(secrets.id).await.is_ok());
    assert!(!workspace_cards(&admin, &plugins)
        .await
        .contains(&card_id(secrets.id)));

    // --- At most MAX_APP_REPORT_CARDS per app ------------------------------
    let mut fillers = Vec::new();
    for index in 3..MAX_APP_REPORT_CARDS {
        let filler = admin
            .create_report(
                report(
                    &format!("Filler {index}"),
                    &format!("SELECT name FROM {NOTE}"),
                    ReportVisibility::Workspace,
                ),
                context(),
            )
            .await
            .expect("filler");
        admin
            .add_app_card(&plugins, APP, filler.id, context())
            .await
            .expect("filler card");
        changes += 1;
        fillers.push(filler);
    }
    assert!(matches!(
        admin.add_app_card(&plugins, APP, loose.id, context()).await,
        Err(ObjectError::Conflict("apps.cards_limit_reached"))
    ));

    // --- Deleting a report takes it off every app -------------------------
    let filler = fillers.pop().expect("a filler");
    admin
        .delete_report(filler.id, filler.version, context())
        .await
        .expect("deleted");
    assert!(!workspace_cards(&admin, &plugins)
        .await
        .contains(&card_id(filler.id)));
    admin
        .add_app_card(&plugins, APP, loose.id, context())
        .await
        .expect("room again");
    changes += 1;
    assert_eq!(
        workspace_cards(&admin, &plugins).await.len(),
        MAX_APP_REPORT_CARDS - 1,
        "the plugin's report shows once, as the plugin's card"
    );
    changes
}
