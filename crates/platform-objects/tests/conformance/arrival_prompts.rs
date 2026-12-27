//! Arrival prompts on every backend (ADR 0041 §13): what a device may ask
//! its member about on arriving is read as that member, names only their
//! own records of today that the prompt's action would run on, and only at
//! the address their card shows, where they may read its coordinates.

use super::field_service::field_service;
use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::arrival_prompts::{arrival_texts, ArrivalAnswer};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const PROMPT: &str = "platform.fieldservice:start_visit";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

fn address(line: &str, coordinates: Option<(f64, f64)>) -> Value {
    let mut address = json!({"line1": line, "locality": "Lisboa", "country": "PT"});
    if let Some((latitude, longitude)) = coordinates {
        address["latitude"] = json!(latitude);
        address["longitude"] = json!(longitude);
    }
    address
}

async fn asked(member: &ObjectService, plugins: &[&Manifest]) -> ArrivalAnswer {
    member
        .arrival_candidates(plugins)
        .await
        .expect("arrival candidates")
}

fn names(answer: &ArrivalAnswer) -> Vec<&str> {
    answer
        .candidates
        .iter()
        .map(|candidate| candidate.name.as_str())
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

    // Nothing is due, and the prompt is still one Ana can be asked.
    let none = asked(&ana, &plugins).await;
    assert_eq!(none.prompts, [PROMPT]);
    assert!(none.candidates.is_empty());
    // A member who cannot read visits has no prompt at all.
    assert_eq!(asked(&nobody, &plugins).await, ArrivalAnswer::default());

    let job_at = |name: &'static str, coordinates| {
        let office = &office;
        async move {
            office
                .create_record(
                    JOB,
                    &body(json!({
                        "name": name,
                        field("site_address"): address("Rua do Local 1", coordinates),
                    })),
                    context(),
                )
                .await
                .expect("job")
        }
    };
    let placed = job_at("Placed job", Some((38.7223, -9.1393))).await;
    let unplaced = job_at("Unplaced job", None).await;

    let now = chrono::Utc::now();
    let visit = |member: &ObjectService, name: &str, job: &Record, own: Option<Value>| {
        let member = member.clone();
        let mut values = json!({
            "name": name,
            field("job"): job.public_id,
            field("scheduled_start"): now.to_rfc3339(),
            field("scheduled_end"): (now + chrono::Duration::hours(1)).to_rfc3339(),
        });
        if let Some(own) = own {
            values[field("address")] = own;
        }
        async move {
            member
                .create_record(VISIT, &body(values), context())
                .await
                .expect("visit")
        }
    };
    // Its own address has coordinates.
    let own_place = visit(
        &ana,
        "Own address",
        &unplaced,
        Some(address("Rua das Flores 12", Some((38.7101, -9.1427)))),
    )
    .await;
    // It has none of its own: the job's site address is where.
    visit(&ana, "Job's address", &placed, None).await;
    // Its own has no coordinates: the job's, which its card does not show,
    // is another place.
    visit(&ana, "Vague", &placed, Some(address("Rua sem ponto", None))).await;
    // No coordinates anywhere: never asked about.
    visit(&ana, "Nowhere", &unplaced, None).await;
    // Ben's visit is not Ana's.
    visit(
        &ben,
        "Ben's",
        &placed,
        Some(address("Rua do Ben", Some((38.75, -9.2)))),
    )
    .await;
    // Tomorrow's is not today's.
    ana.create_record(
        VISIT,
        &body(json!({
            "name": "Tomorrow",
            field("job"): placed.public_id,
            field("scheduled_start"): (now + chrono::Duration::days(2)).to_rfc3339(),
        })),
        context(),
    )
    .await
    .expect("a later visit");

    let answer = asked(&ana, &plugins).await;
    let mut found = names(&answer);
    found.sort_unstable();
    assert_eq!(found, ["Job's address", "Own address"]);
    // Those without coordinates are told apart, each with the address its
    // card shows, which for one that has its own is never the job's.
    let unplaced: Vec<_> = answer
        .unplaced
        .iter()
        .map(|due| (due.name.as_str(), due.address.key()))
        .collect();
    let site = format!("{}>{}", field("job"), field("site_address"));
    assert_eq!(
        unplaced,
        [("Vague", field("address")), ("Nowhere", site.clone())]
    );
    let by_name = |answer: &ArrivalAnswer, name: &str| {
        answer
            .candidates
            .iter()
            .find(|candidate| candidate.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} is asked about"))
    };
    let own = by_name(&answer, "Own address");
    assert_eq!((own.latitude, own.longitude), (38.7101, -9.1427));
    assert_eq!(own.record, own_place.public_id);
    assert_eq!(own.version, own_place.version);
    assert_eq!(
        (
            own.prompt.as_str(),
            own.object.as_str(),
            own.action.as_str()
        ),
        (PROMPT, VISIT, "start")
    );
    assert!(own.ends.is_some_and(|ends| ends > own.starts));
    let through = by_name(&answer, "Job's address");
    assert_eq!((through.latitude, through.longitude), (38.7223, -9.1393));
    // Ben is asked about his own only; the office about none of theirs.
    assert_eq!(names(&asked(&ben, &plugins).await), ["Ben's"]);
    assert!(asked(&office, &plugins).await.candidates.is_empty());

    // Started: Start is no longer offered, so it is no longer asked about.
    let started = ana
        .run_quick_action(
            VISIT,
            &own_place.public_id,
            "start",
            RunQuickAction {
                expected_version: own_place.version,
                values: Default::default(),
            },
            context(),
        )
        .await
        .expect("started");
    assert_eq!(names(&asked(&ana, &plugins).await), ["Job's address"]);
    // A stale answer does nothing: the action refuses, as from the card.
    assert!(matches!(
        ana.run_quick_action(
            VISIT,
            &own_place.public_id,
            "start",
            RunQuickAction {
                expected_version: started.version,
                values: Default::default(),
            },
            context(),
        )
        .await,
        Err(ObjectError::Conflict("quick_actions.not_offered"))
    ));

    // Cancelled by the office: no longer asked about.
    let remaining = by_name(&asked(&ana, &plugins).await, "Job's address");
    office
        .update_record(
            VISIT,
            &remaining.record,
            remaining.version,
            &body(json!({field("status"): "cancelled"})),
            context(),
        )
        .await
        .expect("cancelled");
    assert!(asked(&ana, &plugins).await.candidates.is_empty());

    // A site address Ana may not read is never where she is asked.
    let another = visit(&ana, "Hidden place", &placed, None).await;
    assert_eq!(names(&asked(&ana, &plugins).await), ["Hidden place"]);
    // Nor is her visit's own that she may not read: that it is empty, and
    // the job's stands in for it, is not hers to know.
    for (object, name) in [("job", "site_address"), ("visit", "address")] {
        let mut hiding = field_service();
        let id = format!("platform.fieldservice.{name}.read");
        hiding.permissions.push(plugin_contract::PermissionDecl {
            id: id.clone(),
            description: "Read an address".to_owned(),
        });
        hiding
            .objects
            .iter_mut()
            .find(|decl| decl.name == object)
            .and_then(|decl| decl.fields.iter_mut().find(|field| field.name == name))
            .expect("the address")
            .read_permission = Some(id);
        installer
            .install_plugin_objects(&hiding, context())
            .await
            .expect("address hidden");
        let answer = asked(&ana, &plugins).await;
        assert!(answer.candidates.is_empty(), "{name}");
        // Nor is it handed to a device that would look it up.
        for due in &answer.unplaced {
            assert_ne!(due.address.key(), site, "{name}");
            assert_ne!(due.address.key(), field(name), "{name}");
        }
    }
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("site address shown");
    assert_eq!(names(&asked(&ana, &plugins).await), ["Hidden place"]);
    // Reassigned to Ben: it leaves Ana's and joins his.
    office
        .change_owner(
            VISIT,
            &another.public_id,
            ben_id,
            another.version,
            context(),
        )
        .await
        .expect("reassigned");
    assert!(asked(&ana, &plugins).await.candidates.is_empty());
    let mut bens = names(&asked(&ben, &plugins).await)
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    bens.sort_unstable();
    assert_eq!(bens, ["Ben's", "Hidden place"]);

    // The texts are the plugin's, by language, English when it has none.
    let texts = arrival_texts(&plugins, PROMPT, "pt").expect("texts");
    assert_eq!(texts.question, "Vai começar o seu próximo trabalho?");
    assert_eq!(texts.accept, "Começar trabalho");
    let english = arrival_texts(&plugins, PROMPT, "de").expect("texts");
    assert_eq!(english.question, "Are you starting your next job?");
    assert_eq!(english.question_here, "Are you starting a job here?");
    assert_eq!(
        (english.accept.as_str(), english.decline.as_str()),
        ("Start job", "Not now")
    );
    assert!(arrival_texts(&plugins, "platform.fieldservice:nothing", "en").is_none());
}
