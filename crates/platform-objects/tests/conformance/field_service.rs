//! The Field Service plugin's objects on every backend (ADR 0041 slice 6):
//! installing it creates Request, Job, Visit and Checklist item on their
//! paths and sharing models; a request leads to a job, the job to visits
//! and a visit to its checklist, all through ordinary record writes the
//! engine validates; visits stay private to the member they are assigned
//! to, unless a role may view them all; the starting automations note when
//! things happen; and the plugin's reports run as their viewer.

use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use platform_objects::composite::CompositeOutcome;
use platform_objects::replica_definitions::RemoteObject;
use platform_objects::service::ListRecords;
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const REQUEST: &str = "platform.fieldservice:request";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const CHECKLIST_ITEM: &str = "platform.fieldservice:checklist_item";
const STATUS: &str = "platform.fieldservice:status";
const CONTACTS: &str = "platform.contacts";
const PERSON: &str = "platform.contacts:person";
const ORGANISATION: &str = "platform.contacts:organisation";
const SCHEDULED_START: &str = "platform.fieldservice:scheduled_start";
const SCHEDULED_END: &str = "platform.fieldservice:scheduled_end";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

pub fn field_service() -> Manifest {
    Manifest::parse_toml(include_str!(
        "../../../../plugins/field-service/plugin.toml"
    ))
    .expect("the Field Service manifest parses")
}

fn value<'a>(record: &'a Record, name: &str) -> Option<&'a Value> {
    record
        .values
        .get(&field(name))
        .filter(|value| !value.is_null())
}

/// One of Field Service's guided creates, `name`, as `who` may use it.
async fn guided_create(
    who: &ObjectService,
    manifest: &Manifest,
    name: &str,
) -> ResolvedGuidedCreate {
    let guided = who
        .resolve_guided_creates(&[manifest])
        .await
        .expect("guided creates");
    let id = format!("{PLUGIN}:{name}");
    guided
        .into_iter()
        .find(|guided| guided.id == id)
        .unwrap_or_else(|| panic!("{id} is served"))
}

/// Each step's name, kind, whether it is a fallback, and the fields it asks.
fn step_shapes(guided: &ResolvedGuidedCreate) -> Vec<(&str, &str, bool, Vec<String>)> {
    guided
        .steps
        .iter()
        .map(|step| {
            (
                step.name.as_str(),
                step.kind,
                step.fallback,
                step.fields.clone(),
            )
        })
        .collect()
}

/// What enabling Field Service reports its guided creates lack, as
/// (guided create, item).
async fn unresolved(installer: &ObjectService, manifest: &Manifest) -> Vec<(String, String)> {
    installer
        .check_plugin_guided_creates(manifest)
        .await
        .expect("checked")
        .into_iter()
        .map(|issue| (issue.guided_create, issue.item))
        .collect()
}

/// `items` reported for each of New request and New job.
fn for_both(items: &[&str]) -> Vec<(String, String)> {
    ["new_request", "new_job"]
        .iter()
        .flat_map(|guided| {
            items
                .iter()
                .map(|item| ((*guided).to_owned(), (*item).to_owned()))
        })
        .collect()
}

async fn move_to(
    engine: &ObjectService,
    object: &str,
    record: &Record,
    status: &str,
) -> Result<Record, ObjectError> {
    engine
        .update_record(
            object,
            &record.public_id,
            record.version,
            &body(json!({STATUS: status})),
            context(),
        )
        .await
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );

    // --- Install: four objects, on their paths and sharing models ----------
    let installed = installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("install");
    assert_eq!(
        installed.created_objects,
        vec![REQUEST, JOB, VISIT, CHECKLIST_ITEM]
    );
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    for (object, sharing, path) in [
        (REQUEST, SharingModel::Read, Some(STATUS)),
        (JOB, SharingModel::Read, Some(STATUS)),
        (VISIT, SharingModel::Private, Some(STATUS)),
        (CHECKLIST_ITEM, SharingModel::Private, None),
    ] {
        let (described, _) = office.describe(object).await.expect("described");
        assert_eq!(described.sharing_model, sharing, "{object}");
        assert_eq!(described.path_field.as_deref(), path, "{object}");
        assert_eq!(described.owner_plugin.as_deref(), Some(PLUGIN), "{object}");
    }
    // Visits are scheduled by their start and end (ADR 0041 §4), so lists
    // offer Reschedule for them; the other objects are not on a calendar.
    for object in [REQUEST, JOB, CHECKLIST_ITEM] {
        let (described, _) = office.describe(object).await.expect("described");
        assert_eq!(described.calendar_start, None, "{object}");
        assert_eq!(described.calendar_end, None, "{object}");
    }
    let (visit, _) = office.describe(VISIT).await.expect("visit");
    assert_eq!(visit.calendar_start.as_deref(), Some(SCHEDULED_START));
    assert_eq!(visit.calendar_end.as_deref(), Some(SCHEDULED_END));
    // Replica definitions carry them, so a phone offers the same Reschedule.
    let remote = RemoteObject::from_definition(&visit, AccessFlags::default(), None);
    assert_eq!(remote.calendar_start.as_deref(), Some(SCHEDULED_START));
    assert_eq!(remote.calendar_end.as_deref(), Some(SCHEDULED_END));
    let outcomes: Vec<_> = visit
        .field(STATUS)
        .expect("status")
        .options
        .iter()
        .map(|option| (option.value.as_str(), option.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("scheduled", OptionOutcome::Open),
            ("on_the_way", OptionOutcome::Open),
            ("in_progress", OptionOutcome::Open),
            ("done", OptionOutcome::Positive),
            ("cancelled", OptionOutcome::Negative),
        ]
    );
    let start = visit.field(&field("scheduled_start")).expect("start");
    assert_eq!(start.field_type, FieldType::DateTime);
    assert!(start.required && start.indexed);
    assert_eq!(
        visit.field(&field("address")).expect("address").field_type,
        FieldType::Address
    );
    let mut automations: Vec<_> = office
        .automations(VISIT)
        .await
        .expect("automations")
        .into_iter()
        .map(|automation| (automation.name, automation.active))
        .collect();
    automations.sort();
    assert_eq!(
        automations,
        [
            ("finished_at_on_done".to_owned(), true),
            ("started_at_on_start".to_owned(), true)
        ]
    );

    // --- A request comes in, is assessed and converted ---------------------
    let address = json!({"line1": "Rua Augusta 100", "locality": "Lisboa",
                         "postcode": "1100-053", "country": "PT"});
    let request = office
        .create_record(
            REQUEST,
            &body(json!({
                "name": "Boiler makes a noise",
                field("client_name"): "Maria Silva",
                field("client_phone"): "+351 912 345 678",
                field("address"): address,
                field("source"): "phone",
                field("preferred_date"): "2027-01-12",
                field("preferred_time"): "morning",
            })),
            context(),
        )
        .await
        .expect("a request");
    assert!(
        request.public_id.starts_with("req"),
        "{}",
        request.public_id
    );
    assert_eq!(value(&request, "status"), Some(&json!("new")));
    assert_eq!(value(&request, "converted_at"), None);
    // A preferred date is a date, with a time of day from the list.
    assert_eq!(
        value(&request, "preferred_date"),
        Some(&json!("2027-01-12"))
    );
    assert_eq!(value(&request, "preferred_time"), Some(&json!("morning")));
    let refused = move_to(&office, REQUEST, &request, "quoted")
        .await
        .expect_err("only the path's values");
    assert!(!codes(&refused).is_empty(), "{refused:?}");
    let assessing = move_to(&office, REQUEST, &request, "assessing")
        .await
        .expect("assessing");

    // --- The job, made from the request --------------------------------------
    let job = office
        .create_record(
            JOB,
            &body(json!({
                "name": "Boiler service",
                field("client_name"): "Maria Silva",
                field("client_phone"): "+351 912 345 678",
                field("site_address"): address,
                field("description"): "Annual service and the noise",
                field("instructions"): "Ring the bell twice",
            })),
            context(),
        )
        .await
        .expect("a job");
    assert!(job.public_id.starts_with("job"), "{}", job.public_id);
    assert_eq!(value(&job, "status"), Some(&json!("unscheduled")));
    let converted = office
        .update_record(
            REQUEST,
            &assessing.public_id,
            assessing.version,
            &body(json!({STATUS: "converted", field("converted_job"): job.public_id})),
            context(),
        )
        .await
        .expect("converted");
    assert_eq!(
        value(&converted, "converted_job"),
        Some(&json!(job.public_id))
    );
    let converted_at = value(&converted, "converted_at")
        .cloned()
        .expect("the automation notes when it was converted");
    let edited = office
        .update_record(
            REQUEST,
            &converted.public_id,
            converted.version,
            &body(json!({field("description"): "Noise from the boiler"})),
            context(),
        )
        .await
        .expect("an edit");
    assert_eq!(
        value(&edited, "converted_at"),
        Some(&converted_at),
        "noted once"
    );

    // --- Visits: a technician's, kept private to them ----------------------
    let technician_role = Uuid::now_v7();
    let office_role = Uuid::now_v7();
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
    for (object, access) in [
        (REQUEST, read_only),
        (JOB, read_only),
        (VISIT, own),
        (CHECKLIST_ITEM, own),
    ] {
        office
            .set_object_permission(object, technician_role, access, context())
            .await
            .expect("technician access");
        office
            .set_object_permission(
                object,
                office_role,
                AccessFlags {
                    delete: true,
                    view_all: true,
                    modify_all: true,
                    ..own
                },
                context(),
            )
            .await
            .expect("office access");
    }
    let ana_id = Uuid::now_v7();
    let ana = service(&store, caller(tenant, ana_id, &[], &[technician_role]));
    let ben_id = Uuid::now_v7();
    let ben = service(&store, caller(tenant, ben_id, &[], &[technician_role]));
    let dispatcher = service(&store, caller(tenant, Uuid::now_v7(), &[], &[office_role]));

    // --- The Jobs app (ADR 0041 §6), resolved as each member ---------------
    let manifest = field_service();
    let plugins: [&Manifest; 1] = [&manifest];
    let item_ids = |apps: &[ResolvedApp]| -> Vec<(String, Vec<String>)> {
        apps.iter()
            .map(|app| {
                (
                    app.id.clone(),
                    app.items.iter().map(|item| item.id.clone()).collect(),
                )
            })
            .collect()
    };
    let every_item = vec![
        "objects.platform.fieldservice:request".to_owned(),
        "objects.platform.fieldservice:job".to_owned(),
        "objects.platform.fieldservice:visit".to_owned(),
        "objects.platform.fieldservice:visit.calendar".to_owned(),
    ];
    let apps = ana.resolve_apps(&plugins, true).await.expect("apps");
    assert_eq!(
        item_ids(&apps),
        [("platform.fieldservice:jobs".to_owned(), every_item.clone())]
    );
    assert_eq!(apps[0].label, "Jobs");
    assert_eq!(apps[0].icon, "jobs");
    assert_eq!(
        apps[0].items[3].route,
        "/o/platform.fieldservice:visit?view=calendar"
    );
    assert_eq!(
        item_ids(&dispatcher.resolve_apps(&plugins, true).await.expect("apps")),
        [("platform.fieldservice:jobs".to_owned(), every_item)]
    );
    // Its Today cards (ADR 0041 §5), the next visit first, each answered
    // as the member.
    let card_ids = |apps: &[ResolvedApp]| -> Vec<String> {
        apps.iter()
            .flat_map(|app| app.cards.iter().map(|card| card.id.clone()))
            .collect()
    };
    assert_eq!(
        card_ids(&apps),
        [
            "platform.fieldservice:next_visit",
            "platform.fieldservice:done_today",
            "platform.fieldservice:todays_visits",
            "platform.fieldservice:requests_to_assess",
            "platform.fieldservice:unscheduled_jobs",
        ]
    );
    // The plugin's reports are not added yet, so the unscheduled jobs card
    // is offered with no heading link rather than one to a missing report.
    assert_eq!(apps[0].cards[4].route, None);
    assert_eq!(
        apps[0].cards[0].route.as_deref(),
        Some("/o/platform.fieldservice:visit?view=calendar")
    );
    for card in card_ids(&apps) {
        ana.answer_dashboard_card(&plugins, &card, true)
            .await
            .unwrap_or_else(|error| panic!("{card}: {error:?}"));
    }
    // Done today compares with yesterday, counted as the member too.
    let done = ana
        .answer_dashboard_card(&plugins, "platform.fieldservice:done_today", true)
        .await
        .expect("done today");
    assert_eq!(
        serde_json::to_value(&done).expect("json")["compare"],
        json!({"label": "yesterday", "count": 0})
    );
    // A member who reads only visits sees visits and the schedule.
    let visits_role = Uuid::now_v7();
    office
        .set_object_permission(VISIT, visits_role, read_only, context())
        .await
        .expect("visits only");
    let visits_only = service(&store, caller(tenant, Uuid::now_v7(), &[], &[visits_role]));
    assert_eq!(
        item_ids(
            &visits_only
                .resolve_apps(&plugins, true)
                .await
                .expect("apps")
        ),
        [(
            "platform.fieldservice:jobs".to_owned(),
            vec![
                "objects.platform.fieldservice:visit".to_owned(),
                "objects.platform.fieldservice:visit.calendar".to_owned(),
            ]
        )]
    );
    assert_eq!(
        card_ids(
            &visits_only
                .resolve_apps(&plugins, true)
                .await
                .expect("apps")
        ),
        [
            "platform.fieldservice:next_visit",
            "platform.fieldservice:done_today",
            "platform.fieldservice:todays_visits",
        ],
        "only the cards over visits"
    );
    // A member who reads none of them is not offered the app.
    let nobody = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));
    assert!(nobody
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());

    let refused = ana
        .create_record(VISIT, &body(json!({"name": "First visit"})), context())
        .await
        .expect_err("a visit needs its job and start");
    let missing = codes(&refused);
    assert!(!missing.is_empty(), "{refused:?}");
    let refused = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "First visit",
                field("job"): job.public_id,
                field("scheduled_start"): "2026-12-09T09:00:00Z",
                field("address"): {"line1": "Rua Augusta 100", "latitude": 38.7},
            })),
            context(),
        )
        .await
        .expect_err("a latitude without a longitude");
    assert!(
        codes(&refused).contains(&"records.address_coordinates_invalid"),
        "{refused:?}"
    );
    let anas = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "First visit",
                field("job"): job.public_id,
                field("scheduled_start"): "2026-12-09T09:00:00Z",
                field("scheduled_end"): "2026-12-09T11:00:00Z",
                field("address"): address,
            })),
            context(),
        )
        .await
        .expect("Ana's visit");
    assert!(anas.public_id.starts_with("vis"), "{}", anas.public_id);
    assert_eq!(
        anas.owner_id,
        Some(ana_id),
        "the owner is the assigned member"
    );
    assert_eq!(value(&anas, "status"), Some(&json!("scheduled")));
    assert!(
        matches!(
            ben.get_record(VISIT, &anas.public_id, false).await,
            Err(ObjectError::NotFound)
        ),
        "another technician does not see Ana's visit"
    );
    dispatcher
        .get_record(VISIT, &anas.public_id, false)
        .await
        .expect("the office views every visit");
    // A technician reads jobs but does not change them.
    ana.get_record(JOB, &job.public_id, false)
        .await
        .expect("a technician reads the job");
    assert!(matches!(
        move_to(&ana, JOB, &job, "scheduled").await,
        Err(ObjectError::PermissionDenied)
    ));

    // The office schedules a visit and assigns it to Ben: an owner change.
    let bens = dispatcher
        .create_record(
            VISIT,
            &body(json!({
                "name": "Follow-up visit",
                field("job"): job.public_id,
                field("scheduled_start"): "2026-12-10T14:00:00Z",
            })),
            context(),
        )
        .await
        .expect("a visit the office makes");
    let bens = dispatcher
        .change_owner(VISIT, &bens.public_id, ben_id, bens.version, context())
        .await
        .expect("assigned to Ben");
    ben.get_record(VISIT, &bens.public_id, false)
        .await
        .expect("Ben sees the visit assigned to him");
    assert!(matches!(
        ana.get_record(VISIT, &bens.public_id, false).await,
        Err(ObjectError::NotFound)
    ));
    // The calendar asks for visits that start in its days or are still
    // going when they start, so the scheduled end is indexed.
    let calendar = |from: &str, to: &str| {
        format!(
            "SELECT name, version, {SCHEDULED_END} AS calendar_end_value, {SCHEDULED_START} AS calendar_value FROM {VISIT} \
             WHERE ({SCHEDULED_START} >= {from} OR {SCHEDULED_END} > {from}) AND {SCHEDULED_START} < {to} ORDER BY {SCHEDULED_START} ASC"
        )
    };
    for (from, to, expected) in [
        (
            "2026-12-09T10:00:00Z",
            "2026-12-11T00:00:00Z",
            vec!["First visit", "Follow-up visit"],
        ),
        (
            "2026-12-09T11:00:00Z",
            "2026-12-11T00:00:00Z",
            vec!["Follow-up visit"],
        ),
        ("2026-12-09T00:00:00Z", "2026-12-09T09:00:00Z", vec![]),
    ] {
        let found = dispatcher
            .query(QueryRequest {
                q: calendar(from, to),
                ..QueryRequest::default()
            })
            .await
            .unwrap_or_else(|error| panic!("{from}: {error:?}"));
        let names: Vec<&str> = found
            .rows
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert_eq!(names, expected, "{from} to {to}");
    }

    let job = move_to(&office, JOB, &job, "scheduled")
        .await
        .expect("the job is scheduled");

    // --- The checklist, on Ana's visit -------------------------------------
    for (position, label) in [(1, "Check the pressure"), (2, "Bleed the radiators")] {
        let item = ana
            .create_record(
                CHECKLIST_ITEM,
                &body(json!({
                    "name": label,
                    field("visit"): anas.public_id,
                    field("position"): position,
                })),
                context(),
            )
            .await
            .expect("a checklist item");
        assert!(item.public_id.starts_with("chk"), "{}", item.public_id);
        let done = ana
            .update_record(
                CHECKLIST_ITEM,
                &item.public_id,
                item.version,
                &body(json!({field("done"): true, field("note"): "Fine"})),
                context(),
            )
            .await
            .expect("ticked");
        assert_eq!(value(&done, "done"), Some(&json!(true)));
        assert!(matches!(
            ben.get_record(CHECKLIST_ITEM, &item.public_id, false).await,
            Err(ObjectError::NotFound)
        ));
    }
    assert!(
        ben.create_record(
            CHECKLIST_ITEM,
            &body(json!({"name": "Not his", field("visit"): anas.public_id})),
            context(),
        )
        .await
        .is_err(),
        "no checklist item on a visit Ben cannot see"
    );
    assert!(
        office
            .delete_record(JOB, &job.public_id, job.version, context())
            .await
            .is_err(),
        "a job with visits is not deleted from under them"
    );

    // --- Ana's visit along its path, with its times noted ------------------
    let on_the_way = move_to(&ana, VISIT, &anas, "on_the_way")
        .await
        .expect("on the way");
    assert_eq!(value(&on_the_way, "started_at"), None);
    let started = move_to(&ana, VISIT, &on_the_way, "in_progress")
        .await
        .expect("started");
    let started_at = value(&started, "started_at")
        .cloned()
        .expect("started at is noted");
    let finished = ana
        .update_record(
            VISIT,
            &started.public_id,
            started.version,
            &body(json!({STATUS: "done", field("completion_notes"): "Serviced; noise was a loose panel"})),
            context(),
        )
        .await
        .expect("done");
    assert_eq!(value(&finished, "started_at"), Some(&started_at));
    assert!(
        value(&finished, "finished_at").is_some(),
        "finished at is noted"
    );
    let job = move_to(&office, JOB, &job, "done").await.expect("job done");
    assert!(
        value(&job, "completed_at").is_some(),
        "completed at is noted"
    );
    // A time the member gives stands.
    let given = ana
        .update_record(
            VISIT,
            &finished.public_id,
            finished.version,
            &body(json!({field("finished_at"): "2026-12-09T10:45:00Z"})),
            context(),
        )
        .await
        .expect("a corrected time");
    let given_at = value(&given, "finished_at")
        .and_then(Value::as_str)
        .expect("finished at");
    assert!(given_at.starts_with("2026-12-09T10:45:00"), "{given_at}");

    // --- Reports, as their viewer ------------------------------------------
    let added = installer
        .put_plugin_reports(&field_service(), context())
        .await
        .expect("the plugin's reports");
    assert!(added.skipped.is_empty(), "{:?}", added.skipped);
    assert_eq!(
        added.created,
        [
            "visits_by_status_this_week",
            "jobs_done_this_month",
            "requests_by_source",
            "unscheduled_jobs"
        ]
    );
    let reports = office.list_reports().await.expect("reports");
    assert_eq!(reports.len(), 4);
    for report in &reports {
        assert_eq!(report.owner_plugin.as_deref(), Some(PLUGIN));
        for viewer in [&office, &ana] {
            viewer
                .run_report(report.id, None, None)
                .await
                .unwrap_or_else(|error| panic!("{} runs: {error:?}", report.name));
        }
    }
    let report = |name: &str| {
        reports
            .iter()
            .find(|report| report.plugin_report.as_deref() == Some(name))
            .map(|report| report.id)
            .expect("report")
    };
    let (_, done) = office
        .run_report(report("jobs_done_this_month"), None, None)
        .await
        .expect("jobs done");
    assert_eq!(
        done.rows[0].get("jobs").and_then(Value::as_f64),
        Some(1.0),
        "{:?}",
        done.rows
    );
    let (_, sources) = office
        .run_report(report("requests_by_source"), None, None)
        .await
        .expect("by source");
    assert_eq!(sources.rows.len(), 1, "{:?}", sources.rows);
    assert_eq!(sources.rows[0].get(&field("source")), Some(&json!("phone")));

    // --- New request before Contacts' people are in service ----------------
    // (ADR 0046 §10 slice 2.) Contacts' people and organisations are not in
    // service, so the customer and place steps ask the request's fallback
    // fields.
    let manifest = field_service();
    let new_request = guided_create(&office, &manifest, "new_request").await;
    assert_eq!(new_request.id, "platform.fieldservice:new_request");
    assert_eq!(new_request.label, "New request");
    assert_eq!(new_request.object, REQUEST);
    let work = (
        "work",
        "fields",
        false,
        vec![
            "name".to_owned(),
            field("description"),
            field("preferred_date"),
            field("preferred_time"),
            field("source"),
        ],
    );
    let fallback_customer = (
        "customer",
        "fields",
        true,
        vec![field("client_name"), field("client_phone")],
    );
    let fallback_place = ("property", "fields", true, vec![field("address")]);
    let review = ("review", "review", false, vec![]);
    assert_eq!(
        step_shapes(&new_request),
        vec![
            fallback_customer.clone(),
            fallback_place.clone(),
            work.clone(),
            review.clone(),
        ]
    );
    assert!(new_request.steps.iter().all(|step| step.sets.is_empty()));
    // New job asks the same way: the job's own name, phone and site.
    let new_job = guided_create(&office, &manifest, "new_job").await;
    assert_eq!(new_job.label, "New job");
    assert_eq!(new_job.object, JOB);
    let job_work = (
        "work",
        "fields",
        false,
        vec![
            "name".to_owned(),
            field("description"),
            field("instructions"),
        ],
    );
    assert_eq!(
        step_shapes(&new_job),
        vec![
            fallback_customer.clone(),
            ("site", "fields", true, vec![field("site_address")]),
            job_work.clone(),
            (
                "first_visit",
                "optional_record",
                false,
                vec![
                    "name".to_owned(),
                    SCHEDULED_START.to_owned(),
                    SCHEDULED_END.to_owned()
                ]
            ),
            review.clone(),
        ]
    );
    // The first visit is made after the job and points at it.
    let first_visit = &new_job.steps[3];
    assert_eq!(first_visit.object.as_deref(), Some(VISIT));
    assert_eq!(
        first_visit.main_field.as_deref(),
        Some(field("job").as_str())
    );
    // As the wizard sends them: the job, then its visit linked to it.
    let made = office
        .composite(
            &serde_json::from_value(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "main", "object": JOB,
                 "values": {"name": "Fit radiators", field("client_name"): "Rita Lopes"}},
                {"method": "create", "reference": "r2", "object": VISIT,
                 "values": {"name": "First fix", field("job"): "@{main.id}",
                            SCHEDULED_START: "2027-01-04T09:00:00Z",
                            SCHEDULED_END: "2027-01-04T12:00:00Z"}},
            ]}))
            .expect("a composite"),
            context(),
        )
        .await
        .expect("made together");
    let done: Vec<&Record> = made
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            CompositeOutcome::Done { record, .. } => Some(record.as_ref()),
            _ => None,
        })
        .collect();
    let [radiators, first_fix] = done.as_slice() else {
        panic!("both made: {made:?}");
    };
    assert_eq!(value(first_fix, "job"), Some(&json!(radiators.public_id)));
    // New visit picks its job, or makes one, then asks when and where.
    let new_visit = guided_create(&office, &manifest, "new_visit").await;
    assert_eq!(new_visit.object, VISIT);
    assert_eq!(
        step_shapes(&new_visit),
        vec![
            ("job", "pick_or_create", false, vec![]),
            (
                "when",
                "fields",
                false,
                vec![SCHEDULED_START.to_owned(), SCHEDULED_END.to_owned()]
            ),
            (
                "visit",
                "fields",
                false,
                vec!["name".to_owned(), field("address")]
            ),
            review.clone(),
        ]
    );
    let pick_job = &new_visit.steps[0];
    assert_eq!(pick_job.objects, [JOB]);
    assert_eq!(pick_job.sets.len(), 1);
    assert_eq!(
        (
            pick_job.sets[0].field.as_str(),
            pick_job.sets[0].part.as_str()
        ),
        (field("job").as_str(), "id")
    );
    let new_job_option = &pick_job.create_options[0];
    assert_eq!(new_job_option.name, "new_job");
    assert_eq!(
        new_job_option.records[0].fields,
        [
            "name".to_owned(),
            field("client_name"),
            field("client_phone"),
            field("site_address"),
        ]
    );
    // New visit with a new job: the job and the visit together, as the
    // wizard sends them.
    let made = office
        .composite(
            &serde_json::from_value(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "r1", "object": JOB,
                 "values": {"name": "Replace boiler", field("client_name"): "Rui Costa"}},
                {"method": "create", "reference": "main", "object": VISIT,
                 "values": {"name": "Survey", field("job"): "@{r1.id}",
                            SCHEDULED_START: "2026-12-28T09:00:00Z",
                            SCHEDULED_END: "2026-12-28T10:00:00Z"}},
            ]}))
            .expect("a composite"),
            context(),
        )
        .await
        .expect("made together");
    let done: Vec<&Record> = made
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            CompositeOutcome::Done { record, .. } => Some(record.as_ref()),
            _ => None,
        })
        .collect();
    let [new_job_record, survey] = done.as_slice() else {
        panic!("both made: {made:?}");
    };
    assert_eq!(value(survey, "job"), Some(&json!(new_job_record.public_id)));
    assert_eq!(value(new_job_record, "status"), Some(&json!("unscheduled")));
    // Enabling reports the Contacts objects the workspace lacks, and goes on.
    assert_eq!(
        unresolved(&installer, &manifest).await,
        for_both(&[ORGANISATION, PERSON, "platform.contacts:property"])
    );

    // --- New request searches Contacts' people and organisations -----------
    // Interim (2026-12-21): until ADR 0045's accounts and contacts land, the
    // customer step picks or makes one of Contacts' people or organisations
    // and links it as the request's Customer.
    let contacts_installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, CONTACTS),
    );
    contacts_installer
        .install_plugin_objects(&super::contacts::contacts(), context())
        .await
        .expect("install Contacts");
    contacts_installer
        .resume_plugin_objects(CONTACTS, context())
        .await
        .expect("enable Contacts");
    // Installed but dormant until the workspace's cutover: still the
    // fallback, and only the property is missing now.
    let dormant = guided_create(&office, &manifest, "new_request").await;
    assert_eq!(step_shapes(&dormant)[0], fallback_customer);
    assert_eq!(
        unresolved(&installer, &manifest).await,
        for_both(&["platform.contacts:property"])
    );
    // The cutover wakes them, and the request's Customer takes them.
    let woken = contacts_installer
        .wake_plugin_objects(CONTACTS, &[PERSON, ORGANISATION], context())
        .await
        .expect("wake Contacts' objects");
    let mut job_joined: Vec<_> = woken
        .joined
        .iter()
        .filter(|entry| entry.object == JOB)
        .map(|entry| (entry.field.as_str(), entry.target.as_str()))
        .collect();
    job_joined.sort();
    assert_eq!(
        job_joined,
        [
            (field("customer").as_str(), ORGANISATION),
            (field("customer").as_str(), PERSON)
        ]
    );
    let mut joined: Vec<_> = woken
        .joined
        .iter()
        .filter(|entry| entry.object == REQUEST)
        .map(|entry| (entry.field.as_str(), entry.target.as_str()))
        .collect();
    joined.sort();
    let customer_field = field("customer");
    assert_eq!(
        joined,
        [
            (customer_field.as_str(), ORGANISATION),
            (customer_field.as_str(), PERSON)
        ]
    );
    let (described, _) = office.describe(REQUEST).await.expect("request");
    let customer = described.field(&customer_field).expect("customer");
    assert_eq!(customer.field_type, FieldType::RelatedTo);
    let mut targets = customer.reference_objects.clone();
    targets.sort();
    assert_eq!(targets, [ORGANISATION, PERSON]);

    let new_request = guided_create(&office, &manifest, "new_request").await;
    assert_eq!(
        step_shapes(&new_request),
        vec![
            ("customer", "pick_or_create", false, vec![]),
            fallback_place,
            work,
            review,
        ]
    );
    // New job's customer step takes them too.
    let new_job = guided_create(&office, &manifest, "new_job").await;
    assert_eq!(new_job.steps[0].kind, "pick_or_create");
    assert_eq!(new_job.steps[0].objects, [PERSON, ORGANISATION]);
    assert_eq!(
        new_job.steps[0].sets[0].field,
        field("customer"),
        "the job's Customer"
    );
    let customer_step = &new_request.steps[0];
    assert_eq!(customer_step.objects, [PERSON, ORGANISATION]);
    let options: Vec<_> = customer_step
        .create_options
        .iter()
        .map(|option| {
            (
                option.name.as_str(),
                option
                    .records
                    .iter()
                    .map(|record| (record.object.as_str(), record.fields.clone()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        options,
        [
            (
                "new_person",
                vec![(
                    PERSON,
                    vec![
                        "platform.contacts:first_name".to_owned(),
                        "platform.contacts:last_name".to_owned(),
                        "platform.contacts:telephone".to_owned(),
                        "platform.contacts:email".to_owned(),
                    ]
                )]
            ),
            (
                "new_organisation",
                vec![(
                    ORGANISATION,
                    vec![
                        "name".to_owned(),
                        "platform.contacts:telephone".to_owned(),
                        "platform.contacts:email".to_owned(),
                    ]
                )]
            ),
        ]
    );
    let sets: Vec<_> = customer_step
        .sets
        .iter()
        .map(|set| (set.field.as_str(), set.step.as_str(), set.part.as_str()))
        .collect();
    assert_eq!(sets, [(customer_field.as_str(), "customer", "id")]);

    // The member searches by name, as the wizard does, and finds the person
    // already kept; the request links them, and the text fields stay empty.
    let silva = office
        .create_record(
            PERSON,
            &body(json!({
                "platform.contacts:first_name": "Ana",
                "platform.contacts:last_name": "Silva",
                "platform.contacts:telephone": "+351 913 000 111",
            })),
            context(),
        )
        .await
        .expect("a person");
    office
        .create_record(
            PERSON,
            &body(json!({"platform.contacts:last_name": "Costa"})),
            context(),
        )
        .await
        .expect("another person");
    let search = |text: &str| ListRecords {
        limit: Some(5),
        search: Some(text.to_owned()),
        ..ListRecords::default()
    };
    for text in ["Ana", "silva", "ana sil"] {
        let found: Vec<_> = office
            .list_records(PERSON, search(text))
            .await
            .expect("searched")
            .records
            .into_iter()
            .map(|record| record.public_id)
            .collect();
        assert_eq!(found, [silva.public_id.as_str()], "{text}");
    }
    // The wizard's search matches names; global search, which matching
    // will use, also finds them by a part of their phone number.
    let by_phone: Vec<_> = office
        .search(SearchRequest {
            q: "913".into(),
            object: Some(PERSON.into()),
            limit: None,
        })
        .await
        .expect("global search")
        .into_iter()
        .flat_map(|group| group.records)
        .map(|hit| hit.public_id)
        .collect();
    assert_eq!(by_phone, [silva.public_id.as_str()]);
    let picked = office
        .create_record(
            REQUEST,
            &body(json!({
                "name": "Leaking tap",
                customer_field.as_str(): silva.public_id,
            })),
            context(),
        )
        .await
        .expect("a request for Ana");
    assert_eq!(value(&picked, "customer"), Some(&json!(silva.public_id)));
    assert_eq!(value(&picked, "client_name"), None);
    // An organisation can be the customer too.
    let acme = office
        .create_record(ORGANISATION, &body(json!({"name": "Acme"})), context())
        .await
        .expect("an organisation");
    let for_acme = office
        .create_record(
            REQUEST,
            &body(json!({"name": "Office heating", customer_field.as_str(): acme.public_id})),
            context(),
        )
        .await
        .expect("a request for Acme");
    assert_eq!(value(&for_acme, "customer"), Some(&json!(acme.public_id)));
    // New person makes the person and the request together, as the wizard
    // sends them: one composite, all or none.
    let made = office
        .composite(
            &serde_json::from_value(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "r1", "object": PERSON,
                 "values": {"platform.contacts:first_name": "João",
                            "platform.contacts:last_name": "Pereira",
                            "platform.contacts:telephone": "+351 914 222 333"}},
                {"method": "create", "reference": "main", "object": REQUEST,
                 "values": {"name": "No hot water", customer_field.as_str(): "@{r1.id}"}},
            ]}))
            .expect("a composite"),
            context(),
        )
        .await
        .expect("made together");
    let done: Vec<&Record> = made
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            CompositeOutcome::Done { record, .. } => Some(record.as_ref()),
            _ => None,
        })
        .collect();
    let [joao, linked] = done.as_slice() else {
        panic!("both made: {made:?}");
    };
    assert_eq!(joao.name, "João Pereira");
    assert_eq!(value(linked, "customer"), Some(&json!(joao.public_id)));
    // Requests kept before keep their client's name and phone.
    let kept = office
        .get_record(REQUEST, &request.public_id, false)
        .await
        .expect("the first request");
    assert_eq!(value(&kept, "client_name"), Some(&json!("Maria Silva")));
    assert_eq!(value(&kept, "customer"), None);

    // --- Disabling hides everything; enabling brings it back ---------------
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspend");
    assert!(office
        .get_record(VISIT, &anas.public_id, false)
        .await
        .is_err());
    assert!(office.list_reports().await.expect("reports").is_empty());
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    ana.get_record(VISIT, &anas.public_id, false)
        .await
        .expect("back");
}
