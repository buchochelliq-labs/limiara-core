//! Activities in progress on every backend (ADR 0054 §2, §4): what a
//! device may show its member as in progress is read as that member,
//! names only their own records the declaration's picklist holds for,
//! the earliest started first, and only with a start they may read.

use super::field_service::field_service;
use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::progress_activities::{progress_texts, ProgressAnswer};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const ACTIVITY: &str = "platform.fieldservice:visit_in_progress";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

/// The plugin with `name` of its visit readable only with a permission no
/// one here has.
fn hiding(name: &str) -> Manifest {
    let mut manifest = field_service();
    let permission = format!("platform.fieldservice.{name}.read");
    manifest.permissions.push(plugin_contract::PermissionDecl {
        id: permission.clone(),
        description: "Read one of a visit's times".to_owned(),
    });
    manifest
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .and_then(|object| object.fields.iter_mut().find(|field| field.name == name))
        .expect("the field")
        .read_permission = Some(permission);
    manifest
}

async fn shown(member: &ObjectService, plugins: &[&Manifest]) -> ProgressAnswer {
    member
        .progress_candidates(plugins)
        .await
        .expect("progress candidates")
}

fn records(answer: &ProgressAnswer) -> Vec<&str> {
    answer
        .candidates
        .iter()
        .map(|candidate| candidate.record.as_str())
        .collect()
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );
    let manifest = field_service();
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
    let read_only = AccessFlags {
        read: true,
        ..AccessFlags::default()
    };
    let own = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for (object, access) in [(JOB, read_only), (VISIT, own)] {
        office
            .set_object_permission(object, technician, access, context())
            .await
            .expect("technician access");
    }
    let ana = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let ben_id = Uuid::now_v7();
    let ben = service(&store, caller(tenant, ben_id, &[], &[technician]));
    let nobody = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));

    // Nothing is in progress, and the declaration is still one Ana can be
    // shown, with the fields a page needs to tell the same of a record.
    let none = shown(&ana, &plugins).await;
    assert!(none.candidates.is_empty());
    assert_eq!(none.offers.len(), 1);
    let offer = &none.offers[0];
    assert_eq!(
        (
            offer.activity.as_str(),
            offer.object.as_str(),
            offer.when_field.as_str(),
            offer.since_field.as_str()
        ),
        (
            ACTIVITY,
            VISIT,
            "platform.fieldservice:status",
            "platform.fieldservice:started_at"
        )
    );
    assert_eq!(offer.when_values, ["in_progress"]);
    let earlier = offer.earlier.as_ref().expect("the state before");
    assert_eq!(
        (earlier.when_values.as_slice(), earlier.since_field.as_str()),
        (
            &["on_the_way".to_owned()][..],
            "platform.fieldservice:set_off_at"
        )
    );
    // A member who cannot read visits is shown nothing at all.
    assert_eq!(shown(&nobody, &plugins).await, ProgressAnswer::default());

    let job = office
        .create_record(JOB, &body(json!({"name": "Boiler job"})), context())
        .await
        .expect("job");
    let now = chrono::Utc::now();
    let visit = |member: &ObjectService, name: &str, status: &str, hours_ago: i64| {
        let member = member.clone();
        let mut values = json!({
            "name": name,
            field("job"): job.public_id,
            field("status"): status,
            field("scheduled_start"): now.to_rfc3339(),
        });
        if hours_ago > 0 {
            values[field("started_at")] =
                json!((now - chrono::Duration::hours(hours_ago)).to_rfc3339());
        }
        async move {
            member
                .create_record(VISIT, &body(values), context())
                .await
                .expect("visit")
        }
    };
    // Scheduled: not in progress.
    let scheduled = visit(&ana, "Scheduled", "scheduled", 0).await;
    assert!(shown(&ana, &plugins).await.candidates.is_empty());
    // Two in progress: the earliest started is first.
    let later = visit(&ana, "Later", "in_progress", 1).await;
    let earlier = visit(&ana, "Earlier", "in_progress", 2).await;
    // Ben's is not Ana's.
    let bens = visit(&ben, "Ben's", "in_progress", 3).await;
    let answer = shown(&ana, &plugins).await;
    assert_eq!(records(&answer), [&earlier.public_id, &later.public_id]);
    let first = &answer.candidates[0];
    assert_eq!(
        (first.activity.as_str(), first.object.as_str()),
        (ACTIVITY, VISIT)
    );
    assert_eq!(
        first.since.timestamp(),
        (now - chrono::Duration::hours(2)).timestamp()
    );
    assert_eq!(records(&shown(&ben, &plugins).await), [&bens.public_id]);
    assert!(shown(&office, &plugins).await.candidates.is_empty());

    // Started with the ordinary quick action: in progress since now.
    let started = ana
        .run_quick_action(
            VISIT,
            &scheduled.public_id,
            "start",
            RunQuickAction {
                expected_version: scheduled.version,
                values: Default::default(),
            },
            context(),
        )
        .await
        .expect("started");
    let answer = shown(&ana, &plugins).await;
    assert_eq!(
        records(&answer),
        [&earlier.public_id, &later.public_id, &started.public_id]
    );
    assert!(answer.candidates[2].since >= now - chrono::Duration::seconds(5));

    // Done: no longer in progress.
    ana.update_record(
        VISIT,
        &earlier.public_id,
        earlier.version,
        &body(json!({field("status"): "done"})),
        context(),
    )
    .await
    .expect("done");
    assert_eq!(
        records(&shown(&ana, &plugins).await),
        [&later.public_id, &started.public_id]
    );
    // Deleted: gone.
    office_deletes(&office, &started).await;
    assert_eq!(records(&shown(&ana, &plugins).await), [&later.public_id]);

    // On the way: after what is in progress, however long ago she set off,
    // and counted from when she did, not from an earlier start.
    let leaving = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "Leaving",
                field("job"): job.public_id,
                field("status"): "on_the_way",
                field("scheduled_start"): now.to_rfc3339(),
                field("set_off_at"): (now - chrono::Duration::hours(6)).to_rfc3339(),
            })),
            context(),
        )
        .await
        .expect("on the way");
    let answer = shown(&ana, &plugins).await;
    assert_eq!(records(&answer), [&later.public_id, &leaving.public_id]);
    assert!(!answer.candidates[0].earlier && answer.candidates[1].earlier);
    assert_eq!(
        answer.candidates[1].since.timestamp(),
        (now - chrono::Duration::hours(6)).timestamp()
    );
    // Set off to another since: that one is the one she is on the way to. One
    // left on the way for a day does not hide it.
    let on_the_way = |name: &str, minutes_ago: i64| {
        let ana = ana.clone();
        let values = json!({
            "name": name,
            field("job"): job.public_id,
            field("status"): "on_the_way",
            field("scheduled_start"): now.to_rfc3339(),
            field("set_off_at"): (now - chrono::Duration::minutes(minutes_ago)).to_rfc3339(),
        });
        async move {
            ana.create_record(VISIT, &body(values), context())
                .await
                .expect("on the way")
        }
    };
    let newer = on_the_way("Newer", 60).await;
    assert_eq!(
        records(&shown(&ana, &plugins).await),
        [&later.public_id, &newer.public_id, &leaving.public_id]
    );
    // More of them than one answer holds hide neither what is in progress,
    // whether it was made before them or after, nor the last set off to.
    let mut forgotten = Vec::new();
    for index in 0..i64::from(progress_activities::MAX_PROGRESS_RECORDS) + 1 {
        forgotten.push(on_the_way("Forgotten", 26 * 60 + index).await);
    }
    let last = on_the_way("Last", 1).await;
    let working = visit(&ana, "Working", "in_progress", 1).await;
    let answer = shown(&ana, &plugins).await;
    let working_now: Vec<&str> = answer
        .candidates
        .iter()
        .filter(|candidate| !candidate.earlier)
        .map(|candidate| candidate.record.as_str())
        .collect();
    assert_eq!(working_now.len(), 2, "{working_now:?}");
    assert!(working_now.contains(&later.public_id.as_str()));
    assert!(working_now.contains(&working.public_id.as_str()));
    assert_eq!(
        records(&answer)[2..5],
        [&last.public_id, &newer.public_id, &leaving.public_id]
    );
    for record in forgotten.iter().chain([&last, &newer, &working]) {
        office_deletes(&office, record).await;
    }

    // Reassigned on the way: Ben has not set off, so nothing says he has,
    // and an edit does not say so either. His own setting off does.
    let handed = on_the_way("Handed over", 30).await;
    let handed = office
        .change_owner(VISIT, &handed.public_id, ben_id, handed.version, context())
        .await
        .expect("reassigned on the way");
    assert_eq!(handed.values.get(&field("set_off_at")), None);
    let handed = ben
        .update_record(
            VISIT,
            &handed.public_id,
            handed.version,
            &body(json!({field("completion_notes"): "Bring the ladder"})),
            context(),
        )
        .await
        .expect("a note");
    assert_eq!(handed.values.get(&field("set_off_at")), None);
    assert_eq!(records(&shown(&ben, &plugins).await), [&bens.public_id]);
    let mut handed = handed;
    for status in ["scheduled", "on_the_way"] {
        handed = ben
            .update_record(
                VISIT,
                &handed.public_id,
                handed.version,
                &body(json!({field("status"): status})),
                context(),
            )
            .await
            .expect("moved");
    }
    assert_eq!(
        records(&shown(&ben, &plugins).await),
        [&bens.public_id, &handed.public_id]
    );
    office_deletes(&office, &handed).await;

    // When she set off hidden from her: that state is left out, and the
    // visit in progress is not.
    let hidden = hiding("set_off_at");
    installer
        .install_plugin_objects(&hidden, context())
        .await
        .expect("set off at hidden");
    let answer = shown(&ana, &plugins).await;
    assert_eq!(records(&answer), [&later.public_id]);
    assert_eq!(answer.offers[0].earlier, None);
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("set off at shown");
    // Put back: gone.
    let leaving = ana
        .update_record(
            VISIT,
            &leaving.public_id,
            leaving.version,
            &body(json!({field("status"): "scheduled"})),
            context(),
        )
        .await
        .expect("put back");
    assert_eq!(records(&shown(&ana, &plugins).await), [&later.public_id]);
    office_deletes(&office, &leaving).await;

    // An automation the workspace deleted is not added back by an upgrade:
    // only one whose fields arrive with the upgrade is.
    let gone = office
        .automations(VISIT)
        .await
        .expect("automations")
        .into_iter()
        .find(|automation| automation.name == "set_off_at_on_the_way")
        .expect("the automation");
    office
        .delete_automation(VISIT, &gone.name, gone.version, context())
        .await
        .expect("deleted");
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("installed again");
    assert!(office
        .automations(VISIT)
        .await
        .expect("automations")
        .iter()
        .all(|automation| automation.name != "set_off_at_on_the_way"));

    // A start Ana may not read gives nothing, and no declaration either.
    installer
        .install_plugin_objects(&hiding("started_at"), context())
        .await
        .expect("started at hidden");
    assert_eq!(shown(&ana, &plugins).await, ProgressAnswer::default());
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("started at shown");
    assert_eq!(records(&shown(&ana, &plugins).await), [&later.public_id]);

    // Reassigned to Ben: it leaves Ana's and joins his, after his own.
    office
        .change_owner(VISIT, &later.public_id, ben_id, later.version, context())
        .await
        .expect("reassigned");
    assert!(shown(&ana, &plugins).await.candidates.is_empty());
    assert_eq!(
        records(&shown(&ben, &plugins).await),
        [&bens.public_id, &later.public_id]
    );

    // The plugin's objects out of service: nothing is shown.
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspended");
    assert_eq!(shown(&ben, &plugins).await, ProgressAnswer::default());

    // The texts are the plugin's, by language, English when it has none.
    let texts = progress_texts(&plugins, ACTIVITY, "pt").expect("texts");
    assert_eq!(texts.label, "Visita em curso");
    assert_eq!(texts.earlier.as_deref(), Some("A caminho"));
    assert_eq!(texts.arrival.as_deref(), Some("Chegada cerca das {time}"));
    assert_eq!(
        texts.setting,
        "Mostrar no ecrã bloqueado a visita para onde vai ou em que está a trabalhar"
    );
    let english = progress_texts(&plugins, ACTIVITY, "de").expect("texts");
    assert_eq!(english.label, "Visit in progress");
    assert_eq!(english.earlier.as_deref(), Some("On the way"));
    assert_eq!(
        english.setting,
        "Show on the lock screen the visit you are on the way to or working on"
    );
    assert!(progress_texts(&plugins, "platform.fieldservice:nothing", "en").is_none());
}

async fn office_deletes(office: &ObjectService, record: &Record) {
    office
        .delete_record(VISIT, &record.public_id, record.version, context())
        .await
        .expect("deleted");
}
