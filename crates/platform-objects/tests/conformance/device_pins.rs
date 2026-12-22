//! Device pins on every backend (ADR 0041 §8, "Always on the device"):
//! Field Service pins a member's visits from yesterday to a week ahead,
//! with their jobs and checklist items. The pin is checked when the plugin
//! is installed, so a cap out of range or a filter that does not bound
//! what it keeps refuses the installation with a stable code. The server
//! answers a pin as the member, so it never names a record they may not
//! read, and replica definitions carry it to the device.

use super::field_service::field_service;
use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use chrono::{Duration, Utc};
use platform_objects::replica_definitions::RemoteObject;
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const CHECKLIST_ITEM: &str = "platform.fieldservice:checklist_item";
const REQUEST: &str = "platform.fieldservice:request";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

/// Field Service's manifest with its pin changed by `edit`.
fn edited(edit: impl Fn(String) -> String) -> Manifest {
    let source = include_str!("../../../../plugins/field-service/plugin.toml").to_owned();
    let changed = edit(source.clone());
    assert_ne!(changed, source, "the edit applies");
    Manifest::parse_toml(&changed).expect("the edited manifest parses")
}

fn refused_with(result: Result<PluginObjectsInstalled, ObjectError>) -> Vec<&'static str> {
    match result {
        Ok(installed) => panic!("installed: {installed:?}"),
        Err(error) => codes(&error),
    }
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );

    // --- A pin is checked at install ----------------------------------------
    let too_many = edited(|source| source.replace("cap = 500", "cap = 50000"));
    assert_eq!(
        refused_with(installer.install_plugin_objects(&too_many, context()).await),
        vec![device_pins::DEVICE_PIN_CAP_INVALID]
    );
    let none = edited(|source| source.replace("cap = 500", "cap = 0"));
    assert_eq!(
        refused_with(installer.install_plugin_objects(&none, context()).await),
        vec![device_pins::DEVICE_PIN_CAP_INVALID]
    );
    // Only the owner: every visit the member will ever own.
    let unbounded = edited(|source| {
        source.replace(
            "filter = \"owner = $me AND platform.fieldservice:scheduled_start >= YESTERDAY AND platform.fieldservice:scheduled_start <= NEXT_N_DAYS:7\"",
            "filter = \"owner = $me\"",
        )
    });
    assert_eq!(
        refused_with(
            installer
                .install_plugin_objects(&unbounded, context())
                .await
        ),
        vec![device_pins::DEVICE_PIN_UNBOUNDED]
    );
    // A lower bound alone, or bounds an OR can widen, bound nothing.
    for filter in [
        "platform.fieldservice:scheduled_start >= YESTERDAY",
        "platform.fieldservice:scheduled_start >= YESTERDAY OR platform.fieldservice:scheduled_start <= TOMORROW",
        // A field that is not indexed cannot bound the pin either.
        "platform.fieldservice:started_at >= YESTERDAY AND platform.fieldservice:started_at <= TOMORROW",
        // A bound under NOT does not count: NOT widens what it allows.
        "NOT platform.fieldservice:scheduled_start < YESTERDAY AND platform.fieldservice:scheduled_start <= TOMORROW",
        // Nor does a bound that is no date.
        "platform.fieldservice:scheduled_start >= YESTERDAY AND platform.fieldservice:scheduled_start <= NULL",
    ] {
        let manifest = edited(|source| {
            source.replace(
                "owner = $me AND platform.fieldservice:scheduled_start >= YESTERDAY AND platform.fieldservice:scheduled_start <= NEXT_N_DAYS:7",
                filter,
            )
        });
        assert_eq!(
            refused_with(installer.install_plugin_objects(&manifest, context()).await),
            vec![device_pins::DEVICE_PIN_UNBOUNDED],
            "{filter}"
        );
    }
    let through_lookup = edited(|source| {
        source.replace(
            "filter = \"owner = $me AND",
            "filter = \"platform.fieldservice:job.name = 'x' AND",
        )
    });
    assert_eq!(
        refused_with(
            installer
                .install_plugin_objects(&through_lookup, context())
                .await
        ),
        vec![device_pins::DEVICE_PIN_INVALID]
    );
    // A refused installation leaves nothing behind.
    assert!(matches!(
        office.describe(VISIT).await,
        Err(ObjectError::NotFound)
    ));

    // --- The pin as shipped installs and reaches replicas -------------------
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let (visit, _) = office.describe(VISIT).await.expect("visit");
    let pin = visit.device_pin.clone().expect("visits are pinned");
    assert_eq!(pin.cap, 500);
    assert_eq!(pin.lookups, vec![field("job")]);
    assert_eq!(
        pin.children,
        vec![DevicePinChild {
            object: CHECKLIST_ITEM.into(),
            field: field("visit"),
        }]
    );
    let remote = RemoteObject::from_definition(&visit, AccessFlags::default(), None);
    assert_eq!(remote.device_pin.as_ref(), Some(&pin));
    for object in [REQUEST, JOB, CHECKLIST_ITEM] {
        let (described, _) = office.describe(object).await.expect("described");
        assert_eq!(described.device_pin, None, "{object}");
    }

    // --- The server answers the pin as the member ---------------------------
    let technician = Uuid::now_v7();
    let own = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for (object, access) in [
        (
            JOB,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
        ),
        (VISIT, own),
        (CHECKLIST_ITEM, own),
    ] {
        office
            .set_object_permission(object, technician, access, context())
            .await
            .expect("technician access");
    }
    let ana = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let ben = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let job = office
        .create_record(JOB, &body(json!({"name": "Boiler service"})), context())
        .await
        .expect("job");
    let other_job = office
        .create_record(JOB, &body(json!({"name": "Not visited soon"})), context())
        .await
        .expect("job");
    let at = |days: i64| (Utc::now() + Duration::days(days)).to_rfc3339();
    let visit_on = |who: &ObjectService, job: &Record, days: i64, name: &str| {
        let who = who.clone();
        let values = body(json!({
            "name": name,
            field("job"): job.public_id,
            field("scheduled_start"): at(days),
        }));
        async move {
            who.create_record(VISIT, &values, context())
                .await
                .expect("visit")
        }
    };
    let today = visit_on(&ana, &job, 0, "Today").await;
    let soon = visit_on(&ana, &job, 3, "In three days").await;
    let later = visit_on(&ana, &other_job, 20, "In three weeks").await;
    let past = visit_on(&ana, &other_job, -5, "Last week").await;
    let bens = visit_on(&ben, &job, 1, "Ben's").await;
    let item = ana
        .create_record(
            CHECKLIST_ITEM,
            &body(json!({"name": "Bleed the radiators", field("visit"): today.public_id})),
            context(),
        )
        .await
        .expect("item");
    let later_item = ana
        .create_record(
            CHECKLIST_ITEM,
            &body(json!({"name": "Not yet", field("visit"): later.public_id})),
            context(),
        )
        .await
        .expect("item");

    let pinned = ana.pinned_records().await.expect("pinned");
    let mut visits = pinned.get(VISIT).cloned().unwrap_or_default();
    visits.sort();
    let mut expected = vec![today.public_id.clone(), soon.public_id.clone()];
    expected.sort();
    assert_eq!(
        visits, expected,
        "Ana's visits in the window, no one else's"
    );
    assert_eq!(pinned.get(JOB), Some(&vec![job.public_id.clone()]));
    assert_eq!(
        pinned.get(CHECKLIST_ITEM),
        Some(&vec![item.public_id.clone()])
    );
    for id in [
        &later.public_id,
        &past.public_id,
        &bens.public_id,
        &later_item.public_id,
        &other_job.public_id,
    ] {
        assert!(
            pinned.values().all(|ids| !ids.contains(id)),
            "{id} is not pinned"
        );
    }

    // A pin never widens access: reassigned away, the visit is no longer
    // pinned for Ana, and her checklist item on it stays hers only while
    // she can read it.
    office
        .change_owner(
            VISIT,
            &soon.public_id,
            ben.caller().user_id(),
            soon.version,
            context(),
        )
        .await
        .expect("reassigned");
    let pinned = ana.pinned_records().await.expect("pinned");
    assert_eq!(pinned.get(VISIT), Some(&vec![today.public_id.clone()]));
    let bens_pins = ben.pinned_records().await.expect("pinned");
    let mut visits = bens_pins.get(VISIT).cloned().unwrap_or_default();
    visits.sort();
    let mut expected = vec![soon.public_id.clone(), bens.public_id.clone()];
    expected.sort();
    assert_eq!(visits, expected);

    // A member who may not read visits has no pins at all.
    let reader = Uuid::now_v7();
    office
        .set_object_permission(
            JOB,
            reader,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("jobs only");
    let jobs_only = service(&store, caller(tenant, Uuid::now_v7(), &[], &[reader]));
    assert!(jobs_only.pinned_records().await.expect("pinned").is_empty());
}

/// The cap keeps the earliest records first, with all their children: a
/// pin whose children run past the cap keeps today's in full and drops the
/// later ones. The check of a pin's bounds is of its shape only: a bound
/// years ahead installs, and the cap is what limits what it keeps.
pub async fn run_cap(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );
    let manifest = edited(|source| {
        source
            .replace("cap = 500", "cap = 3")
            .replace("NEXT_N_DAYS:7", "2999-12-31")
    });
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("a far-future bound installs: the check is of shape only");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let technician = Uuid::now_v7();
    let own = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for (object, access) in [
        (
            JOB,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
        ),
        (VISIT, own),
        (CHECKLIST_ITEM, own),
    ] {
        office
            .set_object_permission(object, technician, access, context())
            .await
            .expect("technician access");
    }
    let ana = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let job = office
        .create_record(JOB, &body(json!({"name": "Boiler service"})), context())
        .await
        .expect("job");
    let visit_on = |days: i64, name: &str| {
        let ana = ana.clone();
        let values = body(json!({
            "name": name,
            field("job"): job.public_id,
            field("scheduled_start"): (Utc::now() + Duration::days(days)).to_rfc3339(),
        }));
        async move {
            ana.create_record(VISIT, &values, context())
                .await
                .expect("visit")
        }
    };
    // The later visit and its items are made first, so they come first by
    // id: the cap must not keep them for that.
    let later = visit_on(2, "In two days").await;
    let today = visit_on(0, "Today").await;
    let mut later_items = Vec::new();
    for step in ["Later one", "Later two", "Later three"] {
        later_items.push(
            ana.create_record(
                CHECKLIST_ITEM,
                &body(json!({"name": step, field("visit"): later.public_id})),
                context(),
            )
            .await
            .expect("item")
            .public_id,
        );
    }
    let mut today_items = Vec::new();
    for step in ["Isolate", "Bleed", "Refill"] {
        today_items.push(
            ana.create_record(
                CHECKLIST_ITEM,
                &body(json!({"name": step, field("visit"): today.public_id})),
                context(),
            )
            .await
            .expect("item")
            .public_id,
        );
    }
    let pinned = ana.pinned_records().await.expect("pinned");
    let mut kept = pinned.get(CHECKLIST_ITEM).cloned().unwrap_or_default();
    kept.sort();
    today_items.sort();
    assert_eq!(kept, today_items, "today's visit keeps all its items");
}
