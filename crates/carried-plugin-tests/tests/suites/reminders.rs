//! Reminders on every backend (ADR 0054 §2, §5): what a device may remind
//! its member of is read as that member, names only their own records the
//! declaration's picklist holds for, in the next seven days, soonest
//! first, and only with a time they may read.

use super::field_service::field_service;
use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use chrono::{DateTime, Duration, Utc};
use platform_objects::reminders::{reminder_decl, ReminderAnswer};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const REMINDER: &str = "platform.fieldservice:next_visit";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

async fn ahead(
    member: &ObjectService,
    plugins: &[&Manifest],
    now: DateTime<Utc>,
) -> ReminderAnswer {
    member
        .reminder_candidates(plugins, now)
        .await
        .expect("reminder candidates")
}

/// How many minutes ahead of `now` each candidate is, in the order given.
fn minutes(answer: &ReminderAnswer, now: DateTime<Utc>) -> Vec<i64> {
    answer
        .candidates
        .iter()
        .map(|candidate| (candidate.before - now).num_minutes())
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

    // Whole seconds, so what is written is what is read back.
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).expect("now");
    // Nothing is ahead, and the declaration is still one Ana can be offered.
    let none = ahead(&ana, &plugins, now).await;
    assert!(none.candidates.is_empty());
    assert_eq!(none.offers.len(), 1);
    assert_eq!(
        (
            none.offers[0].reminder.as_str(),
            none.offers[0].object.as_str()
        ),
        (REMINDER, VISIT)
    );
    // A member who cannot read visits is offered nothing at all.
    assert_eq!(
        ahead(&nobody, &plugins, now).await,
        ReminderAnswer::default()
    );

    let job = office
        .create_record(JOB, &body(json!({"name": "Boiler job"})), context())
        .await
        .expect("job");
    let visit = |member: &ObjectService, status: &str, start: DateTime<Utc>| {
        let member = member.clone();
        let mut values = json!({
            "name": format!("Visit {status}"),
            field("job"): job.public_id,
            field("status"): status,
            field("scheduled_start"): start.to_rfc3339(),
        });
        if status == "in_progress" {
            values[field("started_at")] = json!(now.to_rfc3339());
        }
        async move {
            member
                .create_record(VISIT, &body(values), context())
                .await
                .expect("visit")
        }
    };
    let day = Duration::days(1);
    // The window: after now, up to seven days ahead, both ends exact.
    visit(&ana, "scheduled", now).await;
    visit(&ana, "scheduled", now - Duration::minutes(5)).await;
    let last = visit(&ana, "scheduled", now + day * 7).await;
    visit(&ana, "scheduled", now + day * 7 + Duration::seconds(1)).await;
    // Made out of order, answered soonest first; on the way counts too.
    let later = visit(&ana, "scheduled", now + Duration::minutes(120)).await;
    visit(&ana, "on_the_way", now + Duration::minutes(20)).await;
    // Neither started, done nor cancelled ones, nor Ben's.
    visit(&ana, "in_progress", now + Duration::minutes(30)).await;
    visit(&ana, "done", now + Duration::minutes(40)).await;
    visit(&ana, "cancelled", now + Duration::minutes(50)).await;
    visit(&ben, "scheduled", now + Duration::minutes(60)).await;
    let answer = ahead(&ana, &plugins, now).await;
    assert_eq!(minutes(&answer, now), [20, 120, 7 * 24 * 60]);
    assert_eq!(
        (
            answer.candidates[0].reminder.as_str(),
            answer.candidates[0].object.as_str()
        ),
        (REMINDER, VISIT)
    );
    assert_eq!(minutes(&ahead(&ben, &plugins, now).await, now), [60]);
    assert!(ahead(&office, &plugins, now).await.candidates.is_empty());
    // Read later, what has passed is no longer ahead.
    let soon = now + Duration::minutes(20);
    assert_eq!(minutes(&ahead(&ana, &plugins, soon).await, now)[0], 120);

    // Moved, then deleted.
    let moved = ana
        .update_record(
            VISIT,
            &later.public_id,
            later.version,
            &body(json!({field("scheduled_start"): (now + Duration::minutes(180)).to_rfc3339()})),
            context(),
        )
        .await
        .expect("moved");
    assert_eq!(
        minutes(&ahead(&ana, &plugins, now).await, now),
        [20, 180, 7 * 24 * 60]
    );
    office
        .delete_record(VISIT, &last.public_id, last.version, context())
        .await
        .expect("deleted");
    assert_eq!(minutes(&ahead(&ana, &plugins, now).await, now), [20, 180]);

    // A time Ana may not read gives nothing, and no declaration either.
    let mut hiding = field_service();
    hiding.permissions.push(plugin_contract::PermissionDecl {
        id: "platform.fieldservice.scheduled_start.read".to_owned(),
        description: "Read when a visit starts".to_owned(),
    });
    hiding
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .and_then(|object| {
            object
                .fields
                .iter_mut()
                .find(|field| field.name == "scheduled_start")
        })
        .expect("scheduled start")
        .read_permission = Some("platform.fieldservice.scheduled_start.read".to_owned());
    installer
        .install_plugin_objects(&hiding, context())
        .await
        .expect("scheduled start hidden");
    assert_eq!(ahead(&ana, &plugins, now).await, ReminderAnswer::default());
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("scheduled start shown");

    // Reassigned to Ben: it leaves Ana's and joins his, in order.
    office
        .change_owner(VISIT, &moved.public_id, ben_id, moved.version, context())
        .await
        .expect("reassigned");
    assert_eq!(minutes(&ahead(&ana, &plugins, now).await, now), [20]);
    assert_eq!(minutes(&ahead(&ben, &plugins, now).await, now), [60, 180]);

    // The plugin's objects out of service: nothing is ahead.
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspended");
    assert_eq!(ahead(&ben, &plugins, now).await, ReminderAnswer::default());

    // The texts are the plugin's, by language, English when it has none.
    let decl = reminder_decl(&plugins, REMINDER).expect("declared");
    assert_eq!(
        decl.notice("en", 30).as_deref(),
        Some("Your next job starts in 30 minutes")
    );
    assert_eq!(
        decl.notice("pt", 10).as_deref(),
        Some("O seu próximo trabalho começa daqui a 10 minutos")
    );
    assert_eq!(
        decl.notice("de", 60).as_deref(),
        Some("Your next job starts in 60 minutes")
    );
    assert!(reminder_decl(&plugins, "platform.fieldservice:nothing").is_none());
}
