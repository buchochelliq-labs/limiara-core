//! Who a visit's job is for and where it is, on every backend (ADR 0041
//! §8, §9): a job's customer picked from Contacts or its client typed on
//! it, and a visit's own address or, without one, its job's. Read when
//! asked, as the member, so a number or an address corrected later is the
//! one shown, records made before are read the same way, and what the
//! member may not read never shows.

use super::field_service::field_service;
use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use platform_objects::action_messages::MESSAGE_FIELD_UNKNOWN;
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const CONTACTS: &str = "platform.contacts";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const PERSON: &str = "platform.contacts:person";
const ORGANISATION: &str = "platform.contacts:organisation";
const TELEPHONE: &str = "platform.contacts:telephone";
const GUARD: &str = "guarded.read";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

/// `manifest` with `name` of `object` behind a permission nobody has.
fn hiding(mut manifest: Manifest, object: &str, name: &str) -> Manifest {
    let id = format!("{}.{GUARD}", manifest.id);
    manifest.permissions.push(plugin_contract::PermissionDecl {
        id: id.clone(),
        description: "Read a guarded field".to_owned(),
    });
    manifest
        .objects
        .iter_mut()
        .find(|decl| decl.name == object)
        .and_then(|decl| decl.fields.iter_mut().find(|field| field.name == name))
        .expect("the field")
        .read_permission = Some(id);
    manifest
}

/// What On my way prepares for `visit`: `(number, text)`, or why not.
async fn message(
    member: &ObjectService,
    visit: &Record,
    locale: &str,
) -> Result<(String, String), PreparedMessage> {
    let sender = MessageSender {
        member_name: Some("Rui Costa".into()),
        workspace_name: Some("Tuga".into()),
    };
    match member
        .prepare_action_message(VISIT, &visit.public_id, "on_my_way", Some(locale), &sender)
        .await
        .expect("an answer")
    {
        PreparedMessage::Ready { to, body } => Ok((to, body)),
        other => Err(other),
    }
}

/// The record of the member's Next visit card.
async fn next(member: &ObjectService, plugins: &[&Manifest]) -> Value {
    let answer = member
        .answer_dashboard_card(plugins, "platform.fieldservice:next_visit", true)
        .await
        .expect("the card");
    serde_json::to_value(answer).expect("json")["record"].clone()
}

/// The member's visits today as a phone with a map is answered them.
async fn todays(member: &ObjectService, plugins: &[&Manifest]) -> Value {
    let answer = member
        .answer_dashboard_card_with_map(plugins, "platform.fieldservice:todays_visits", true)
        .await
        .expect("the card");
    serde_json::to_value(answer).expect("json")
}

/// The client's name as a card shows it.
fn client(record: &Value) -> Option<&str> {
    record["through"]
        .as_array()?
        .iter()
        .find(|shown| shown["key"] == json!(field("client_name")))?["value"]
        .as_str()
}

fn said(name: &str) -> String {
    format!("Hi {name}, this is Rui from Tuga. I am on my way.")
}

/// Whoever is typed on a job may be a person or a business: greeted without
/// a name.
const SAID: &str = "Hi, this is Rui from Tuga. I am on my way.";

fn call(number: &str, name: &str) -> Value {
    json!({"number": number, "name": name})
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let install = |manifest: Manifest| {
        let installer = service(
            &store,
            ObjectCaller::plugin_installer(tenant, office_id, &manifest.id),
        );
        async move {
            installer
                .install_plugin_objects(&manifest, context())
                .await
                .expect("install");
            installer
        }
    };
    let manifest = field_service();
    let plugins: [&Manifest; 1] = [&manifest];
    // Field Service installs before Contacts is there at all.
    install(field_service())
        .await
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");

    let technician = Uuid::now_v7();
    let no_contacts = Uuid::now_v7();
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
    for role in [technician, no_contacts] {
        for (object, access) in [(JOB, read_only), (VISIT, own)] {
            office
                .set_object_permission(object, role, access, context())
                .await
                .expect("access");
        }
    }
    let member = |role: Uuid| service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    let create = |object: &'static str, values: Value| {
        let office = office.clone();
        async move {
            office
                .create_record(object, &body(values), context())
                .await
                .expect(object)
        }
    };
    let change = |object: &'static str, record: Record, values: Value| {
        let office = office.clone();
        async move {
            office
                .update_record(
                    object,
                    &record.public_id,
                    record.version,
                    &body(values),
                    context(),
                )
                .await
                .expect(object)
        }
    };
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    // A visit today of the member's own, as New job's first visit is made:
    // its name, start and end only.
    let visit = |of: &ObjectService, job: &Record, hour: u32, address: Value| {
        let of = of.clone();
        let mut values = json!({
            "name": format!("Visit for {}", job.name),
            field("job"): job.public_id,
            field("scheduled_start"): format!("{today}T{hour:02}:00:00Z"),
            field("scheduled_end"): format!("{today}T{hour:02}:45:00Z"),
        });
        if !address.is_null() {
            values[field("address")] = address;
        }
        async move {
            of.create_record(VISIT, &body(values), context())
                .await
                .expect("visit")
        }
    };

    // --- Before Contacts: the client typed on the job -----------------------
    let typed = create(
        JOB,
        json!({
            "name": "Typed",
            field("client_name"): "Maria Silva",
            field("client_phone"): "+351 912 345 678",
        }),
    )
    .await;
    let ana = member(technician);
    let typed_visit = visit(&ana, &typed, 9, Value::Null).await;
    let to_typed = Ok(("+351912345678".to_owned(), SAID.to_owned()));
    assert_eq!(message(&ana, &typed_visit, "en").await, to_typed);

    // A text of the workspace's own names a customer's details only once
    // Contacts has them.
    let write = |text: &'static str| {
        let office = office.clone();
        async move {
            let template = office
                .action_message_template(VISIT, "on_my_way")
                .await
                .expect("template");
            office
                .update_action_message(
                    VISIT,
                    "on_my_way",
                    UpdateActionMessage {
                        expected_version: template.action.version,
                        body: Some(text.into()),
                    },
                    context(),
                )
                .await
        }
    };
    const TO_CUSTOMER: &str = "{{record.job.customer.name}}: on my way.";
    assert_eq!(
        codes(&write(TO_CUSTOMER).await.expect_err("not in service")),
        [MESSAGE_FIELD_UNKNOWN]
    );

    let contacts = super::contacts::contacts();
    let contacts_installer = install(contacts.clone()).await;
    contacts_installer
        .resume_plugin_objects(CONTACTS, context())
        .await
        .expect("enable Contacts");
    contacts_installer
        .wake_plugin_objects(CONTACTS, &[PERSON, ORGANISATION], context())
        .await
        .expect("wake Contacts' objects");
    for object in [PERSON, ORGANISATION] {
        office
            .set_object_permission(object, technician, read_only, context())
            .await
            .expect("access");
    }
    // An upgrade with Contacts in service reads the message again.
    install(field_service()).await;
    assert_eq!(message(&ana, &typed_visit, "en").await, to_typed);
    let shown = next(&ana, &plugins).await;
    assert_eq!(client(&shown), Some("Maria Silva"));
    assert_eq!(shown["call"], call("+351912345678", "Maria Silva"));
    assert!(shown.get("address").is_none(), "neither has one");

    // --- A person picked from Contacts: nothing typed on the job ------------
    let person = create(
        PERSON,
        json!({
            "platform.contacts:first_name": "João",
            "platform.contacts:last_name": "Pereira",
            TELEPHONE: "+351 914 222 333",
        }),
    )
    .await;
    let site = json!({"line1": "Rua Garrett 45", "locality": "Lisboa", "country": "PT",
                      "latitude": 38.7106, "longitude": -9.1423});
    let picked = create(
        JOB,
        json!({
            "name": "Picked",
            field("customer"): person.public_id,
            field("site_address"): site,
            field("instructions"): "Ring twice",
        }),
    )
    .await;
    let bea = member(technician);
    let first = visit(&bea, &picked, 9, Value::Null).await;
    assert_eq!(
        message(&bea, &first, "en").await,
        Ok(("+351914222333".to_owned(), said("João")))
    );
    assert_eq!(
        message(&bea, &first, "pt-PT").await.expect("a message").1,
        "Olá João, daqui fala Rui, da Tuga. Estou a caminho."
    );
    let shown = next(&bea, &plugins).await;
    assert_eq!(client(&shown), Some("João Pereira"));
    assert_eq!(shown["through"][1]["value"], json!("Ring twice"));
    assert_eq!(shown["call"], call("+351914222333", "João Pereira"));
    // The visit has no address of its own: it takes its job's.
    assert_eq!(shown["address"]["line1"], json!("Rua Garrett 45"));

    // Corrected in Contacts, and on the job: the ones used from then on.
    let person = change(PERSON, person, json!({TELEPHONE: "+351 961 000 999"})).await;
    let moved = json!({"line1": "Rua Augusta 1", "locality": "Lisboa", "country": "PT",
                       "latitude": 38.7101, "longitude": -9.1370});
    let picked = change(JOB, picked, json!({field("site_address"): moved})).await;
    let to_person = Ok(("+351961000999".to_owned(), said("João")));
    assert_eq!(message(&bea, &first, "en").await, to_person);
    let shown = next(&bea, &plugins).await;
    assert_eq!(shown["call"], call("+351961000999", "João Pereira"));
    assert_eq!(shown["address"]["line1"], json!("Rua Augusta 1"));
    // Nothing was copied onto the job or the visit.
    let stored = office
        .get_record(JOB, &picked.public_id, false)
        .await
        .expect("job");
    for name in ["client_name", "client_phone"] {
        assert!(stored.values.get(&field(name)).is_none_or(Value::is_null));
    }
    let stored = bea
        .get_record(VISIT, &first.public_id, false)
        .await
        .expect("visit");
    assert!(stored
        .values
        .get(&field("address"))
        .is_none_or(Value::is_null));

    // A text the workspace wrote before names the client as it always did.
    let ours = write("{{record.job.client_name}}: a caminho.")
        .await
        .expect("our text");
    assert_eq!(
        message(&bea, &first, "en").await.expect("a message").1,
        "João Pereira: a caminho."
    );
    let ours = match write(TO_CUSTOMER).await {
        Ok(named) => named,
        Err(error) => panic!("{ours:?}: {error}"),
    };
    assert_eq!(
        message(&bea, &first, "en").await.expect("a message").1,
        "João Pereira: on my way."
    );
    assert_eq!(
        codes(
            &write("Hi {{record.job.customer.nope}}")
                .await
                .expect_err("no such field")
        ),
        [MESSAGE_FIELD_UNKNOWN]
    );
    office
        .update_action_message(
            VISIT,
            "on_my_way",
            UpdateActionMessage {
                expected_version: ours.version,
                body: None,
            },
            context(),
        )
        .await
        .expect("the plugin's text");

    // --- An organisation ----------------------------------------------------
    let acme = create(
        ORGANISATION,
        json!({"name": "Acme", TELEPHONE: "+351 210 000 111"}),
    )
    .await;
    let for_acme = create(
        JOB,
        json!({"name": "For Acme", field("customer"): acme.public_id}),
    )
    .await;
    let carla = member(technician);
    let acme_visit = visit(&carla, &for_acme, 9, Value::Null).await;
    assert_eq!(
        message(&carla, &acme_visit, "en").await,
        Ok(("+351210000111".to_owned(), said("Acme")))
    );
    let shown = next(&carla, &plugins).await;
    assert_eq!(client(&shown), Some("Acme"));
    assert_eq!(shown["call"], call("+351210000111", "Acme"));

    // --- Both: the customer's first, then the contact typed on the job -------
    let both = create(
        JOB,
        json!({
            "name": "Both",
            field("customer"): person.public_id,
            field("client_name"): "Old name",
            field("client_phone"): "+351 912 000 000",
        }),
    )
    .await;
    let dinis = member(technician);
    let both_visit = visit(&dinis, &both, 9, Value::Null).await;
    assert_eq!(message(&dinis, &both_visit, "en").await, to_person);
    assert_eq!(client(&next(&dinis, &plugins).await), Some("João Pereira"));
    let person = change(PERSON, person, json!({TELEPHONE: null})).await;
    let on_the_job = Ok(("+351912000000".to_owned(), SAID.to_owned()));
    assert_eq!(message(&dinis, &both_visit, "en").await, on_the_job);
    assert_eq!(
        next(&dinis, &plugins).await["call"],
        call("+351912000000", "Old name")
    );
    // No number anywhere: no message, and nothing to call.
    assert_eq!(
        message(&bea, &first, "en").await,
        Err(PreparedMessage::NoNumber)
    );
    let shown = next(&bea, &plugins).await;
    assert!(shown.get("call").is_none(), "{shown}");
    assert_eq!(client(&shown), Some("João Pereira"));
    change(PERSON, person, json!({TELEPHONE: "+351 961 000 999"})).await;

    // --- What the member may not read ---------------------------------------
    // Contacts' number is hidden from her: the job's own, or none.
    install(hiding(contacts.clone(), "person", "telephone")).await;
    assert_eq!(message(&dinis, &both_visit, "en").await, on_the_job);
    assert_eq!(
        message(&bea, &first, "en").await,
        Err(PreparedMessage::NoNumber)
    );
    let shown = next(&bea, &plugins).await;
    assert!(shown.get("call").is_none(), "{shown}");
    assert_eq!(client(&shown), Some("João Pereira"));
    install(contacts.clone()).await;
    // A member who may not read Contacts learns nothing of the customer.
    let eva = member(no_contacts);
    let evas = visit(&eva, &picked, 9, Value::Null).await;
    assert_eq!(
        message(&eva, &evas, "en").await,
        Err(PreparedMessage::Unread)
    );
    let shown = next(&eva, &plugins).await;
    assert_eq!(client(&shown), None);
    assert!(shown.get("call").is_none(), "{shown}");
    assert!(!shown.to_string().contains("Pereira"), "{shown}");
    assert_eq!(shown["address"]["line1"], json!("Rua Augusta 1"));
    let evas_both = visit(&eva, &both, 11, Value::Null).await;
    assert_eq!(message(&eva, &evas_both, "en").await, on_the_job);

    // --- Today's visits, on the list and on the map -------------------------
    let vague = json!({"line1": "Rua sem ponto", "locality": "Lisboa", "country": "PT"});
    let own_place = json!({"line1": "Rua do Carmo 3", "locality": "Lisboa", "country": "PT",
                           "latitude": 38.7120, "longitude": -9.1400});
    let second = visit(&bea, &picked, 11, own_place).await;
    let third = visit(&bea, &picked, 13, vague).await;
    let fourth = visit(&bea, &for_acme, 15, Value::Null).await;
    let answer = todays(&bea, &plugins).await;
    let lines: Vec<_> = answer["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| (client(record), record["address"]["line1"].as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (Some("João Pereira"), Some("Rua Augusta 1")),
            (Some("João Pereira"), Some("Rua do Carmo 3")),
            (Some("João Pereira"), Some("Rua sem ponto")),
            (Some("Acme"), None),
        ]
    );
    // The page hands the map's address back as it was answered.
    let places = |member: &ObjectService, address: &str| {
        let (member, address) = (member.clone(), address.to_owned());
        let ids = [&first, &second, &third, &fourth].map(|visit| visit.public_id.clone());
        async move {
            member
                .record_places(VISIT, &address, &ids)
                .await
                .map(|places| places.into_iter().map(|place| place.at).collect::<Vec<_>>())
        }
    };
    let mapped = answer["map"]["address"]
        .as_str()
        .expect("the map")
        .to_owned();
    assert_eq!(
        places(&bea, &mapped).await.expect("places"),
        [
            Some((38.7101, -9.1370)),
            Some((38.7120, -9.1400)),
            // Its own address wins, though it has no coordinates: the
            // job's would be another place.
            None,
            None,
        ]
    );

    // The job's address is hidden: the visit has none to take.
    install(hiding(field_service(), "job", "site_address")).await;
    assert!(next(&bea, &plugins).await.get("address").is_none());
    let answer = todays(&bea, &plugins).await;
    assert!(answer["records"][0].get("address").is_none());
    assert_eq!(
        places(&bea, &mapped).await.expect("places")[..2],
        [None, Some((38.7120, -9.1400))]
    );
    // The visit's own is hidden: whether it has one is not told, so the
    // job's is not passed off as where the visit is.
    install(hiding(field_service(), "visit", "address")).await;
    let shown = next(&bea, &plugins).await;
    assert!(shown.get("address").is_none(), "{shown}");
    assert!(todays(&bea, &plugins).await.get("map").is_none());
    assert!(matches!(
        places(&bea, &mapped).await,
        Err(ObjectError::NotFound)
    ));
    // The client's name on the job is hidden: so is what stands in for it.
    install(hiding(field_service(), "job", "client_name")).await;
    assert_eq!(client(&next(&bea, &plugins).await), None);
    install(field_service()).await;

    // --- The jobs with no visit scheduled yet -------------------------------
    let unscheduled = office
        .answer_dashboard_card(&plugins, "platform.fieldservice:unscheduled_jobs", true)
        .await
        .expect("the card");
    let unscheduled = serde_json::to_value(unscheduled).expect("json");
    let names: Vec<_> = unscheduled["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| {
            (
                record["name"].as_str(),
                record["fields"][0]["value"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            (Some("Typed"), Some("Maria Silva")),
            (Some("Picked"), Some("João Pereira")),
            (Some("For Acme"), Some("Acme")),
            (Some("Both"), Some("João Pereira")),
        ]
    );
}
