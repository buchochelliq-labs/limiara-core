//! The rules of who a record is for and where it is, one at a time, on
//! every backend (ADR 0041 §8, §9, §10): whose number is dialled and whose
//! name goes with it, whose address stands in for an empty one, and what
//! ends the search for either. `job_customer` follows one day of work
//! through the same rules.

use super::contacts::contacts;
use super::field_service::field_service;
use super::{body, caller, codes, context, field, service, ADMIN_PERMISSIONS};
use async_trait::async_trait;
use platform_objects::action_messages::MESSAGE_FIELD_UNKNOWN;
use platform_objects::record_calls::{declared_numbers, RecordCall};
use platform_objects::record_places::AddressPath;
use platform_objects::*;
use plugin_contract::{CallNumberDecl, Manifest};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const CONTACTS: &str = "platform.contacts";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const PERSON: &str = "platform.contacts:person";
const ORGANISATION: &str = "platform.contacts:organisation";
const TELEPHONE: &str = "platform.contacts:telephone";

fn own(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

fn at(line: &str) -> Value {
    json!({"line1": line, "locality": "Lisboa", "country": "PT",
           "latitude": 38.7106, "longitude": -9.1423})
}

/// `manifest` with `name` of `object` behind a permission nobody has.
fn hiding(mut manifest: Manifest, object: &str, name: &str) -> Manifest {
    let id = format!("{}.guarded.read", manifest.id);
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

/// Counts the transactions opened on a store.
struct Counting {
    store: Arc<dyn ObjectStore>,
    opened: AtomicUsize,
}

#[async_trait]
impl ObjectStore for Counting {
    async fn begin(&self, tenant: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        self.store.begin(tenant).await
    }

    async fn begin_read(&self, tenant: Uuid) -> Result<Box<dyn ObjectTx>, ObjectError> {
        self.opened.fetch_add(1, Ordering::Relaxed);
        self.store.begin_read(tenant).await
    }
}

/// A workspace with Contacts and Field Service, and a technician.
struct Day {
    store: Arc<dyn ObjectStore>,
    counted: Arc<Counting>,
    tenant: Uuid,
    office_id: Uuid,
    office: ObjectService,
    technician: Uuid,
    ana: ObjectService,
    manifest: Manifest,
}

impl Day {
    async fn new(store: Arc<dyn ObjectStore>, tenant: Uuid) -> Self {
        let counted = Arc::new(Counting {
            store,
            opened: AtomicUsize::new(0),
        });
        let store: Arc<dyn ObjectStore> = counted.clone();
        let office_id = Uuid::now_v7();
        let technician = Uuid::now_v7();
        let day = Self {
            office: service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[])),
            ana: service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician])),
            store,
            counted,
            tenant,
            office_id,
            technician,
            manifest: field_service(),
        };
        let installer = day.install(contacts()).await;
        installer
            .resume_plugin_objects(CONTACTS, context())
            .await
            .expect("enable Contacts");
        installer
            .wake_plugin_objects(CONTACTS, &[PERSON, ORGANISATION], context())
            .await
            .expect("wake Contacts' objects");
        day.install(field_service())
            .await
            .resume_plugin_objects(PLUGIN, context())
            .await
            .expect("enable Field Service");
        let read = AccessFlags {
            read: true,
            ..AccessFlags::default()
        };
        let own = AccessFlags {
            create: true,
            edit: true,
            ..read
        };
        for (object, access) in [
            (PERSON, read),
            (ORGANISATION, read),
            (JOB, read),
            (VISIT, own),
        ] {
            day.office
                .set_object_permission(object, day.technician, access, context())
                .await
                .expect("access");
        }
        day
    }

    async fn install(&self, manifest: Manifest) -> ObjectService {
        let installer = service(
            &self.store,
            ObjectCaller::plugin_installer(self.tenant, self.office_id, &manifest.id),
        );
        installer
            .install_plugin_objects(&manifest, context())
            .await
            .expect("install");
        installer
    }

    async fn create(&self, object: &str, values: Value) -> Record {
        self.office
            .create_record(object, &body(values), context())
            .await
            .expect(object)
    }

    /// Sets the workspace's own text of On my way.
    async fn write(&self, text: &str) {
        let template = self
            .office
            .action_message_template(VISIT, "on_my_way")
            .await
            .expect("template");
        let change = UpdateActionMessage {
            expected_version: template.action.version,
            body: Some(text.to_owned()),
        };
        self.office
            .update_action_message(VISIT, "on_my_way", change, context())
            .await
            .expect("a text");
    }

    async fn person(&self, first: &str, last: &str, telephone: Value) -> Record {
        self.create(
            PERSON,
            json!({
                "platform.contacts:first_name": first,
                "platform.contacts:last_name": last,
                TELEPHONE: telephone,
            }),
        )
        .await
    }

    async fn hotel(&self) -> Record {
        self.create(
            ORGANISATION,
            json!({"name": "The Grand Hotel", TELEPHONE: "+351 210 000 111"}),
        )
        .await
    }

    /// A job for `customer`, with a contact typed on it as well.
    async fn job_for(&self, customer: &Record) -> Record {
        self.create(
            JOB,
            json!({
                "name": format!("Job for {}", customer.name),
                own("customer"): customer.public_id,
                own("client_name"): "Maria Silva",
                own("client_phone"): "+351 912 345 678",
                own("site_address"): at("Rua do Local 1"),
            }),
        )
        .await
    }

    /// Ana's visit today.
    async fn visit(&self, job: &Record, hour: u32, address: Value) -> Record {
        let today = chrono::Utc::now().format("%Y-%m-%d");
        let mut values = json!({
            "name": format!("Visit at {hour}"),
            own("job"): job.public_id,
            own("scheduled_start"): format!("{today}T{hour:02}:00:00Z"),
        });
        if !address.is_null() {
            values[own("address")] = address;
        }
        self.ana
            .create_record(VISIT, &body(values), context())
            .await
            .expect("visit")
    }

    async fn card(&self, name: &str) -> Value {
        let answer = self
            .ana
            .answer_dashboard_card_with_map(&[&self.manifest], &own(name), true)
            .await
            .expect("the card");
        serde_json::to_value(answer).expect("json")
    }

    /// Who the record's own page calls.
    async fn call(&self, object: &str, record: &Record) -> Option<(String, Option<String>)> {
        let numbers = declared_numbers(&[&self.manifest], object).expect("declared");
        self.dialled(numbers, object, record).await
    }

    async fn dialled(
        &self,
        numbers: &[CallNumberDecl],
        object: &str,
        record: &Record,
    ) -> Option<(String, Option<String>)> {
        self.ana
            .record_call(numbers, object, &record.public_id)
            .await
            .expect("an answer")
            .map(|RecordCall { number, name }| (number, name))
    }

    async fn message(&self, visit: &Record) -> PreparedMessage {
        let sender = MessageSender {
            member_name: Some("Rui Costa".into()),
            workspace_name: Some("Tuga".into()),
        };
        self.ana
            .prepare_action_message(VISIT, &visit.public_id, "on_my_way", Some("en"), &sender)
            .await
            .expect("an answer")
    }
}

fn who(number: &str, name: &str) -> Option<(String, Option<String>)> {
    Some((number.to_owned(), Some(name.to_owned())))
}

fn ready(to: &str, greeting: &str) -> PreparedMessage {
    PreparedMessage::Ready {
        to: to.to_owned(),
        body: format!("{greeting}, this is Rui from Tuga. I am on my way."),
    }
}

fn number(phone: &str) -> CallNumberDecl {
    CallNumberDecl {
        phone: phone.to_owned(),
        name: None,
    }
}

/// The visit's page, the job's page, the card and the message all reach the
/// customer first, and say whose number it is.
pub async fn one_person_everywhere(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let joao = day
        .person("João", "Pereira", json!("+351 914 222 333"))
        .await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    let to_joao = who("+351914222333", "João Pereira");
    assert_eq!(day.call(JOB, &job).await, to_joao);
    assert_eq!(day.call(VISIT, &visit).await, to_joao);
    assert_eq!(
        day.card("next_visit").await["record"]["call"],
        json!({"number": "+351914222333", "name": "João Pereira"})
    );
    assert_eq!(day.message(&visit).await, ready("+351914222333", "Hi João"));
    // A record nobody may open says nothing.
    let nobody = service(&day.store, caller(tenant, Uuid::now_v7(), &[], &[]));
    let numbers = declared_numbers(&[&day.manifest], JOB).expect("declared");
    assert!(matches!(
        nobody.record_call(numbers, JOB, &job.public_id).await,
        Err(ObjectError::NotFound)
    ));
    assert!(declared_numbers(&[&day.manifest], PERSON).is_none());
    assert!(declared_numbers(&[], JOB).is_none());
}

/// A customer without a number is not greeted at the typed contact's.
pub async fn a_name_goes_with_its_number(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let joao = day.person("João", "Pereira", Value::Null).await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    assert_eq!(
        day.message(&visit).await,
        ready("+351912345678", "Hi Maria Silva")
    );
    assert_eq!(
        day.call(VISIT, &visit).await,
        who("+351912345678", "Maria Silva")
    );
    let card = day.card("next_visit").await;
    assert_eq!(card["record"]["call"]["name"], json!("Maria Silva"));
    assert_eq!(card["record"]["through"][0]["value"], json!("João Pereira"));
    // Nor in a text of the workspace's own, whichever of the customer's
    // fields it names: a name is that of whoever has the number, and the
    // rest of the customer is left out.
    let first = "record.job.customer.first_name";
    let last = "record.job.customer.last_name";
    let full = "record.job.customer.platform.contacts:first_name";
    let texts = [
        (
            format!("Hi {{{{{first}}}}}."),
            "Hi Maria Silva.",
            "Hi João.",
        ),
        (
            format!("Hi {{{{{first}|first_word}}}}."),
            "Hi Maria Silva.",
            "Hi João.",
        ),
        (format!("Hi[[ {{{{{last}}}}}]]."), "Hi.", "Hi Pereira."),
        (format!("Hi[[ {{{{{full}}}}}]]."), "Hi.", "Hi João."),
    ];
    for (text, to_maria, _) in &texts {
        day.write(text).await;
        assert_eq!(
            day.message(&visit).await,
            PreparedMessage::Ready {
                to: "+351912345678".into(),
                body: (*to_maria).into(),
            },
            "{text}"
        );
    }
    let joao = day
        .person("João", "Pereira", json!("+351 914 222 333"))
        .await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 10, Value::Null).await;
    for (text, _, to_joao) in &texts {
        day.write(text).await;
        assert_eq!(
            day.message(&visit).await,
            PreparedMessage::Ready {
                to: "+351914222333".into(),
                body: (*to_joao).into(),
            },
            "{text}"
        );
    }
}

/// A person is greeted by first name, an organisation by its whole name,
/// and no one by a guess.
pub async fn how_each_is_greeted(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let hotel = day.hotel().await;
    let job = day.job_for(&hotel).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    assert_eq!(
        day.message(&visit).await,
        ready("+351210000111", "Hi The Grand Hotel")
    );
    let ana_rita = day
        .person("Ana Rita", "Lopes", json!("+351 961 000 999"))
        .await;
    let job = day.job_for(&ana_rita).await;
    let visit = day.visit(&job, 10, Value::Null).await;
    assert_eq!(
        day.message(&visit).await,
        ready("+351961000999", "Hi Ana Rita")
    );
    // Saved by surname alone: the name there is.
    let lopes = day
        .create(
            PERSON,
            json!({
                "platform.contacts:last_name": "Lopes",
                TELEPHONE: "+351 961 000 888",
            }),
        )
        .await;
    let job = day.job_for(&lopes).await;
    let visit = day.visit(&job, 11, Value::Null).await;
    assert_eq!(
        day.message(&visit).await,
        ready("+351961000888", "Hi Lopes")
    );
    // Typed on the job, and nothing says a person or a business: the whole
    // name, right for both, plain and on one line; with none, no name.
    for (typed, greeting) in [
        (json!("Maria Santos"), "Hi Maria Santos"),
        (json!("The Old Bakery"), "Hi The Old Bakery"),
        (
            json!("The \u{202e}Old\u{200b}  Bakery"),
            "Hi The Old Bakery",
        ),
        (Value::Null, "Hi"),
    ] {
        let job = day
            .create(
                JOB,
                json!({
                    "name": "Typed",
                    "platform.fieldservice:client_name": typed,
                    "platform.fieldservice:client_phone": "+351 912 345 678",
                }),
            )
            .await;
        let visit = day.visit(&job, 12, Value::Null).await;
        assert_eq!(day.message(&visit).await, ready("+351912345678", greeting));
    }
}

/// A customer the member may not open, by sharing, is no one: not their
/// name, not their number.
pub async fn a_private_customer(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let people = day.office.describe(PERSON).await.expect("people").0;
    day.office
        .update_object(
            PERSON,
            serde_json::from_value(json!({
                "expected_version": people.version,
                "sharing_model": "private",
            }))
            .expect("an update"),
            context(),
        )
        .await
        .expect("private people");
    let joao = day
        .person("João", "Pereira", json!("+351 914 222 333"))
        .await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    assert_eq!(
        day.call(JOB, &job).await,
        who("+351912345678", "Maria Silva")
    );
    assert_eq!(
        day.message(&visit).await,
        ready("+351912345678", "Hi Maria Silva")
    );
    let card = day.card("next_visit").await;
    assert!(!card.to_string().contains("Pereira"), "{card}");
    let only = day
        .create(
            JOB,
            json!({"name": "Only", own("customer"): joao.public_id}),
        )
        .await;
    let visit = day.visit(&only, 8, Value::Null).await;
    assert_eq!(day.message(&visit).await, PreparedMessage::Unread);
    assert_eq!(day.call(VISIT, &visit).await, None);
}

/// The visit's own address is hidden, and a second address field, readable,
/// says nothing of where the visit is, empty or not.
pub async fn a_second_address_field(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let joao = day.person("João", "Pereira", Value::Null).await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 9, at("Rua Escondida 5")).await;
    day.office
        .create_field(VISIT, field("parking", FieldType::Address), context())
        .await
        .expect("parking");
    let card = day.card("next_visit").await;
    assert_eq!(card["record"]["address"]["line1"], json!("Rua Escondida 5"));
    day.install(hiding(field_service(), "visit", "address"))
        .await;
    let card = day.card("next_visit").await;
    assert!(card["record"].get("address").is_none(), "{card}");
    day.office
        .update_record(
            VISIT,
            &visit.public_id,
            visit.version,
            &body(json!({"custom:parking": at("Rua do Estacionamento 1")})),
            context(),
        )
        .await
        .expect("parked");
    let card = day.card("next_visit").await;
    assert!(card["record"].get("address").is_none(), "{card}");
}

/// Where a visit is, by the same rule on the map as on its card: the path
/// says which address it is, its job's only while its own is empty.
pub async fn which_address(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let joao = day.person("João", "Pereira", Value::Null).await;
    let job = day.job_for(&joao).await;
    let empty = day.visit(&job, 9, Value::Null).await;
    let vague = json!({"line1": "Rua sem ponto", "locality": "Lisboa", "country": "PT"});
    let vague = day.visit(&job, 10, vague).await;
    let ids = [empty.public_id.clone(), vague.public_id.clone()];
    let own_path = AddressPath::own(own("address"));
    let jobs = AddressPath {
        through: Some(own("job")),
        field: own("site_address"),
    };
    let card = day.card("todays_visits").await;
    let mapped = card["map"]["address"].as_str().expect("a map").to_owned();
    assert_eq!(mapped, format!("{}|{}", own_path.key(), jobs.key()));
    let paths = |address: String| {
        let (ana, ids) = (day.ana.clone(), ids.clone());
        async move {
            ana.record_places(VISIT, &address, &ids)
                .await
                .expect("places")
                .into_iter()
                .map(|place| (place.path, place.at.is_some()))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        paths(mapped.clone()).await,
        [(jobs, true), (own_path.clone(), false)]
    );
    // Text where an address is asked for is not one.
    let text = format!("{}|{}>{}", own("address"), own("job"), own("client_name"));
    assert_eq!(paths(text).await[0], (own_path.clone(), false));
    // The job's is hidden: the visit's own path, and no place.
    day.install(hiding(field_service(), "job", "site_address"))
        .await;
    assert!(paths(mapped).await.iter().all(|(_, placed)| !placed));
}

/// The way to a visit leads where its card shows it and its map places it:
/// at its own address, else at its job's. Its own hidden, there is no way,
/// not even to the job's, which would tell that the visit's is another.
pub async fn where_the_way_leads(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let hotel = day.hotel().await;
    let job = day.job_for(&hotel).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    let visit = day
        .ana
        .run_quick_action(
            VISIT,
            &visit.public_id,
            "on_my_way",
            RunQuickAction {
                expected_version: visit.version,
                values: serde_json::Map::new(),
            },
            context(),
        )
        .await
        .expect("on the way");
    let leads_to = |line: Value| {
        let day = &day;
        async move {
            let map = day.card("todays_visits").await["map"]["address"].clone();
            let card = day.card("next_visit").await;
            assert_eq!(card["journey"]["address"], map, "{card}");
            assert_eq!(card["journey"]["to"], card["record"]["address"], "{card}");
            assert_eq!(card["journey"]["to"]["line1"], line, "{card}");
        }
    };
    leads_to(json!("Rua do Local 1")).await;
    // The job's hidden, the member is still on the way, and is told of no
    // address.
    day.install(hiding(field_service(), "job", "site_address"))
        .await;
    leads_to(Value::Null).await;
    day.install(hiding(field_service(), "visit", "address"))
        .await;
    let nowhere = || async {
        let card = day.card("next_visit").await;
        assert_eq!(card["record"]["id"], json!(visit.public_id), "{card}");
        assert!(card.get("journey").is_none(), "{card}");
        assert!(!card.to_string().contains("Rua "), "{card}");
    };
    nowhere().await;
    day.install(field_service()).await;
    day.office
        .update_record(
            VISIT,
            &visit.public_id,
            visit.version,
            &body(json!({own("address"): at("Rua da Visita 2")})),
            context(),
        )
        .await
        .expect("an address of its own");
    leads_to(json!("Rua da Visita 2")).await;
    day.install(hiding(field_service(), "visit", "address"))
        .await;
    nowhere().await;
}

/// While Contacts is suspended nothing leads to it: a text of the
/// workspace's own cannot name its fields, and what is sent goes without.
pub async fn contacts_suspended(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let joao = day
        .person("João", "Pereira", json!("+351 914 222 333"))
        .await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    let write = || async {
        let template = day
            .office
            .action_message_template(VISIT, "on_my_way")
            .await
            .expect("template");
        day.office
            .update_action_message(
                VISIT,
                "on_my_way",
                UpdateActionMessage {
                    expected_version: template.action.version,
                    body: Some("{{record.job.customer.name}}: on my way.".into()),
                },
                context(),
            )
            .await
    };
    let installer = service(
        &day.store,
        ObjectCaller::plugin_installer(tenant, day.office_id, CONTACTS),
    );
    installer
        .suspend_plugin_objects(CONTACTS, context())
        .await
        .expect("suspend Contacts");
    assert_eq!(
        codes(&write().await.expect_err("not in service")),
        [MESSAGE_FIELD_UNKNOWN]
    );
    // An upgrade of the plugin meanwhile keeps its message.
    day.install(field_service()).await;
    assert_eq!(
        day.message(&visit).await,
        ready("+351912345678", "Hi Maria Silva")
    );
    installer
        .resume_plugin_objects(CONTACTS, context())
        .await
        .expect("resume Contacts");
    write().await.expect("in service again");
    assert_eq!(
        day.message(&visit).await,
        PreparedMessage::Ready {
            to: "+351914222333".into(),
            body: "João Pereira: on my way.".into(),
        }
    );
}

/// A path is followed through at most two references, whatever asks for it.
pub async fn a_third_reference(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let hotel = day.hotel().await;
    let joao = day
        .create(
            PERSON,
            json!({
                "platform.contacts:last_name": "Pereira",
                "platform.contacts:organisation": hotel.public_id,
            }),
        )
        .await;
    let job = day.job_for(&joao).await;
    let visit = day.visit(&job, 9, Value::Null).await;
    let from_job = [number("customer.organisation.telephone")];
    let from_visit = [number("job.customer.organisation.telephone")];
    assert_eq!(
        day.dialled(&from_job, JOB, &job).await,
        Some(("+351210000111".to_owned(), None))
    );
    assert_eq!(day.dialled(&from_visit, VISIT, &visit).await, None);
}

/// Digits in a text are not a number to call.
pub async fn digits_in_a_text(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let job = day
        .create(
            JOB,
            json!({"name": "Texted", own("client_name"): "912 345 678"}),
        )
        .await;
    let asked = [number("client_name")];
    assert_eq!(day.dialled(&asked, JOB, &job).await, None);
}

/// The workspace takes organisations out of a job's customer: the value
/// stays, and no longer leads anywhere.
pub async fn an_object_taken_out(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let hotel = day.hotel().await;
    let job = day.job_for(&hotel).await;
    assert_eq!(
        day.call(JOB, &job).await,
        who("+351210000111", "The Grand Hotel")
    );
    let described = day.office.describe(JOB).await.expect("job").0;
    let customer = described.field(&own("customer")).expect("customer");
    day.office
        .update_field(
            JOB,
            &own("customer"),
            serde_json::from_value(json!({
                "expected_version": customer.version,
                "reference_objects": [PERSON],
            }))
            .expect("an update"),
            context(),
        )
        .await
        .expect("people only");
    assert_eq!(
        day.call(JOB, &job).await,
        who("+351912345678", "Maria Silva")
    );
}

/// A long text that stands in for a card's own field is cut as any other.
pub async fn a_long_text_is_cut(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let mut day = Day::new(store, tenant).await;
    let card = day
        .manifest
        .dashboard_cards
        .iter_mut()
        .find(|card| card.name == "unscheduled_jobs")
        .expect("the card");
    card.prefer
        .insert(own("client_name"), vec!["instructions".to_owned()]);
    day.create(
        JOB,
        json!({"name": "Long", own("instructions"): "a".repeat(1000)}),
    )
    .await;
    let shown = day
        .office
        .answer_dashboard_card(&[&day.manifest], &own("unscheduled_jobs"), true)
        .await
        .expect("the card");
    let shown = serde_json::to_value(shown).expect("json");
    let text = shown["records"][0]["fields"][0]["value"]
        .as_str()
        .expect("text");
    assert_eq!(text.chars().count(), 281);
}

/// Another visit of the same job is one more record to read: the job, its
/// customer and what the member may read of them are read once.
pub async fn a_day_reads_each_record_once(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let day = Day::new(store, tenant).await;
    let joao = day
        .person("João", "Pereira", json!("+351 914 222 333"))
        .await;
    let job = day.job_for(&joao).await;
    let opened = || async {
        let before = day.counted.opened.load(Ordering::Relaxed);
        let card = day.card("todays_visits").await;
        let records = card["records"].as_array().expect("records").clone();
        for record in &records {
            assert_eq!(record["through"][0]["value"], json!("João Pereira"));
            assert_eq!(record["address"]["line1"], json!("Rua do Local 1"));
        }
        let after = day.counted.opened.load(Ordering::Relaxed);
        (records.len(), after - before)
    };
    day.visit(&job, 9, Value::Null).await;
    let (records, one) = opened().await;
    assert_eq!(records, 1);
    for hour in 10..15 {
        day.visit(&job, hour, Value::Null).await;
    }
    let (records, six) = opened().await;
    assert_eq!(records, 6);
    assert_eq!(six - one, 5, "{one} for one visit, {six} for six");
    // A message reads each record once as well: the visit, its job and the
    // customer, with their objects, whatever number of fields it names.
    let visit = day.visit(&job, 8, Value::Null).await;
    let before = day.counted.opened.load(Ordering::Relaxed);
    assert!(matches!(
        day.message(&visit).await,
        PreparedMessage::Ready { .. }
    ));
    let message = day.counted.opened.load(Ordering::Relaxed) - before;
    assert!(message <= 9, "{message}");
}
