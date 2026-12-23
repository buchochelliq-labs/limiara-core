//! Dashboard cards on every backend (ADR 0041 §5): an app's cards are
//! offered to a member only when every object and field their query
//! reads is readable to them; each presentation is answered through the
//! normal query path, so sharing applies to lists and counts alike; `$me`
//! is the member asking, never whoever installed the plugin; a list shows
//! at most ten records; a count card's comparison is answered the same
//! way, and a card whose comparison the member cannot plan is not offered;
//! a card the member cannot use, or one of a suspended plugin, is missing.

use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "example.today";
const VISIT: &str = "example.today:visit";
const NOTE: &str = "example.today:note";
const SECRET_READ: &str = "today.secret.read";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

pub fn manifest() -> Manifest {
    Manifest::parse_toml(
        r#"
manifest_version = 1
id = "example.today"
name = "Today"
version = "0.1.0"
description = "Cards for a Today home"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[[permissions]]
id = "today.secret.read"
description = "Read a visit's secret"

[[objects]]
name = "visit"
label = "Visit"
plural_label = "Visits"
key_prefix = "tvi"
sharing_model = "private"

[[objects.fields]]
name = "start"
label = "Start"
field_type = "date_time"
indexed = true

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
indexed = true
options = [
  { value = "open", label = "Open", default = true },
  { value = "done", label = "Done" },
]

[[objects.fields]]
name = "address"
label = "Address"
field_type = "address"

[[objects.fields]]
name = "secret"
label = "Secret"
field_type = "text"
indexed = true
read_permission = "today.secret.read"

[[objects]]
name = "note"
label = "Note"
plural_label = "Notes"
key_prefix = "tno"
sharing_model = "read"

[[reports]]
name = "visits_by_status"
label = "Visits by status"
query = "SELECT example.today:status, COUNT() visits FROM example.today:visit GROUP BY example.today:status"
chart = "bar"
label_column = "example.today:status"
value_column = "visits"

[[reports]]
name = "every_note"
label = "Every note"
query = "SELECT name FROM example.today:note ORDER BY name"
chart = "table"

[[reports]]
name = "notes_by_name"
label = "Notes by name"
query = "SELECT name, COUNT() notes FROM example.today:note GROUP BY name"
chart = "bar"
label_column = "name"
value_column = "notes"

[[reports]]
name = "secrets"
label = "Secrets"
query = "SELECT COUNT() visits FROM example.today:visit WHERE example.today:secret = 'x'"
chart = "metric"
value_column = "visits"

[[dashboard_cards]]
name = "next_visit"
label = "Next visit"
presentation = "next"
query = "SELECT name, example.today:start, example.today:status FROM example.today:visit WHERE owner = $me AND example.today:status = 'open' ORDER BY example.today:start"
fields = ["example.today:start", "example.today:status"]
target = { object = "visit", view = "calendar" }

[[dashboard_cards]]
name = "my_visits"
label = "My visits"
presentation = "list"
query = "SELECT example.today:status FROM example.today:visit WHERE owner = $me ORDER BY example.today:start"
fields = ["example.today:status"]

[[dashboard_cards]]
name = "all_visits"
label = "Visits"
presentation = "list"
query = "SELECT name, owner FROM example.today:visit ORDER BY example.today:start LIMIT 50"
fields = ["owner"]

[[dashboard_cards]]
name = "open_visits"
label = "Open visits"
description = "Visits still to do"
presentation = "count"
query = "SELECT COUNT() visits FROM example.today:visit WHERE example.today:status = 'open'"
compare = { query = "SELECT COUNT() visits FROM example.today:visit WHERE example.today:status = 'done'", label = "done" }

[[dashboard_cards]]
name = "secret_compare"
label = "Open against secret"
presentation = "count"
query = "SELECT COUNT() FROM example.today:visit WHERE example.today:status = 'open'"
compare = { query = "SELECT COUNT() FROM example.today:visit WHERE example.today:secret = 'x'", label = "secret" }

[[dashboard_cards]]
name = "earlier_than_today"
label = "Today"
presentation = "count"
query = "SELECT COUNT() FROM example.today:visit WHERE example.today:start = TODAY"
compare = { query = "SELECT COUNT() FROM example.today:visit WHERE example.today:start = YESTERDAY", label = "yesterday" }

[[dashboard_cards]]
name = "every_note"
label = "Every note"
presentation = "report"
report = "every_note"

[[dashboard_cards]]
name = "notes_by_name"
label = "Notes by name"
presentation = "report"
report = "notes_by_name"

[[dashboard_cards]]
name = "by_status"
label = "By status"
presentation = "report"
report = "visits_by_status"

[[dashboard_cards]]
name = "secret_visits"
label = "Secret visits"
presentation = "list"
query = "SELECT name FROM example.today:visit WHERE example.today:secret = 'x'"
target = { report = "secrets" }

[[dashboard_cards]]
name = "secrets"
label = "Secrets"
presentation = "report"
report = "secrets"

[[dashboard_cards]]
name = "notes"
label = "Notes"
presentation = "count"
query = "SELECT COUNT() FROM example.today:note"

[[apps]]
name = "today"
label = "Today"
icon = "calendar"
items = [{ object = "visit" }, { object = "note" }]
cards = ["next_visit", "my_visits", "all_visits", "open_visits", "by_status", "secret_visits", "secrets", "notes"]

[[apps]]
name = "compare"
label = "Compare"
icon = "calendar"
items = [{ object = "visit" }]
cards = ["secret_compare", "open_visits", "earlier_than_today"]
"#,
    )
    .expect("the test manifest parses")
}

fn card_ids(apps: &[ResolvedApp]) -> Vec<Vec<String>> {
    apps.iter()
        .map(|app| app.cards.iter().map(|card| card.id.clone()).collect())
        .collect()
}

fn ids(names: &[&str]) -> Vec<String> {
    names
        .iter()
        .map(|name| format!("{PLUGIN}:{name}"))
        .collect()
}

fn records(answer: &CardAnswer) -> Vec<String> {
    match &answer.body {
        CardBody::List { records, .. } => records
            .iter()
            .map(|record| record.name.as_str().unwrap_or_default().to_owned())
            .collect(),
        other => panic!("expected a list, got {other:?}"),
    }
}

fn count(answer: &CardAnswer) -> i64 {
    match &answer.body {
        CardBody::Count { count, .. } => *count,
        other => panic!("expected a count, got {other:?}"),
    }
}

/// A count card's comparison: its label and count.
fn compared(answer: &CardAnswer) -> Option<(String, i64)> {
    match &answer.body {
        CardBody::Count { compare, .. } => compare
            .as_ref()
            .map(|compare| (compare.label.clone(), compare.count)),
        other => panic!("expected a count, got {other:?}"),
    }
}

async fn answer(engine: &ObjectService, plugins: &[&Manifest], card: &str) -> CardAnswer {
    engine
        .answer_dashboard_card(plugins, &format!("{PLUGIN}:{card}"), true)
        .await
        .unwrap_or_else(|error| panic!("{card}: {error:?}"))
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

async fn visit(engine: &ObjectService, name: &str, start: &str, status: &str, address: Value) {
    engine
        .create_record(
            VISIT,
            &body(json!({
                "name": name,
                field("start"): start,
                field("status"): status,
                field("address"): address,
            })),
            context(),
        )
        .await
        .expect("visit");
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin_id = Uuid::now_v7();
    let ana_id = Uuid::now_v7();
    let admin = service(&store, caller(tenant, admin_id, &ADMIN_PERMISSIONS, &[]));
    // Ana enables the plugin: `$me` must still be whoever asks.
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, ana_id, PLUGIN),
    );
    let manifest = manifest();
    let plugins: [&Manifest; 1] = [&manifest];

    // --- Installed but not in service: no cards, and none answered ---------
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    assert!(admin
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());
    missing(&admin, &plugins, "example.today:open_visits").await;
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
    let ana = service(&store, caller(tenant, ana_id, &[], &[technician]));
    let bob = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let carol = service(
        &store,
        caller(tenant, Uuid::now_v7(), &[SECRET_READ], &[technician]),
    );
    let dan = service(&store, caller(tenant, Uuid::now_v7(), &[], &[note_reader]));

    // Ana's day: two open visits, the earlier one with an address, and one
    // done. Bob has twelve open visits, all private to him.
    let lisbon = json!({"line1": "Rua Augusta 100", "locality": "Lisboa",
                        "postcode": "1100-053", "country": "PT"});
    visit(
        &ana,
        "Ana later",
        "2026-12-09T15:00:00Z",
        "open",
        Value::Null,
    )
    .await;
    visit(
        &ana,
        "Ana first",
        "2026-12-09T09:00:00Z",
        "open",
        lisbon.clone(),
    )
    .await;
    visit(
        &ana,
        "Ana done",
        "2026-12-09T07:00:00Z",
        "done",
        Value::Null,
    )
    .await;
    for index in 0..12 {
        visit(
            &bob,
            &format!("Bob {index:02}"),
            &format!("2026-12-10T{:02}:00:00Z", 6 + index),
            "open",
            Value::Null,
        )
        .await;
    }
    ana.create_record(NOTE, &body(json!({"name": "Gate code"})), context())
        .await
        .expect("note");

    // --- `$me` is the member asking --------------------------------------
    let mine = |rows: QueryResult| rows.rows[0]["n"].as_i64().expect("count");
    let query = QueryRequest {
        q: format!("SELECT COUNT() n FROM {VISIT} WHERE owner = $me"),
        ..QueryRequest::default()
    };
    assert_eq!(mine(ana.query(query.clone()).await.expect("ana")), 3);
    assert_eq!(mine(bob.query(query.clone()).await.expect("bob")), 12);
    // An administrator sees every visit, but owns none.
    assert_eq!(mine(admin.query(query.clone()).await.expect("admin")), 0);

    // --- What each member is offered -----------------------------------------
    let offered = |apps: Vec<ResolvedApp>| card_ids(&apps);
    let usual = ids(&[
        "next_visit",
        "my_visits",
        "all_visits",
        "open_visits",
        "by_status",
        "notes",
    ]);
    let comparing = ids(&["open_visits", "earlier_than_today"]);
    assert_eq!(
        offered(ana.resolve_apps(&plugins, true).await.expect("ana")),
        [usual, comparing.clone()],
        "a field hidden from her leaves out the cards that filter on it, \
         in their comparison too"
    );
    assert_eq!(
        offered(carol.resolve_apps(&plugins, true).await.expect("carol")),
        [
            ids(&[
                "next_visit",
                "my_visits",
                "all_visits",
                "open_visits",
                "by_status",
                "secret_visits",
                "secrets",
                "notes",
            ]),
            ids(&["secret_compare", "open_visits", "earlier_than_today"])
        ],
        "with the field's permission, they are offered"
    );
    assert_eq!(
        offered(dan.resolve_apps(&plugins, true).await.expect("dan")),
        [ids(&["notes"])],
        "without read on visits, no visit card is offered"
    );
    assert_eq!(
        offered(ana.resolve_apps(&plugins, false).await.expect("no reports")),
        [
            ids(&[
                "next_visit",
                "my_visits",
                "all_visits",
                "open_visits",
                "notes"
            ]),
            comparing
        ],
        "a host without reports offers no report card"
    );
    let apps = ana.resolve_apps(&plugins, true).await.expect("apps");
    let cards = &apps[0].cards;
    assert_eq!(
        (
            cards[0].label.as_str(),
            cards[0].presentation,
            cards[0].route.as_deref()
        ),
        (
            "Next visit",
            "next",
            Some("/o/example.today:visit?view=calendar")
        )
    );
    assert_eq!(cards[1].route.as_deref(), Some("/o/example.today:visit"));
    assert_eq!(cards[3].description.as_deref(), Some("Visits still to do"));
    assert!(cards[4]
        .route
        .as_deref()
        .is_some_and(|route| route.starts_with("/reports/")));
    let value = serde_json::to_value(&apps[0]).expect("json");
    assert_eq!(value["cards"][0]["id"], json!("example.today:next_visit"));
    // Carol's secret list links to a report she may open.
    let apps = carol.resolve_apps(&plugins, true).await.expect("apps");
    assert!(apps[0].cards[5]
        .route
        .as_deref()
        .is_some_and(|route| route.starts_with("/reports/")));

    // --- next: the first open visit of the member, with its address --------
    let next = answer(&ana, &plugins, "next_visit").await;
    assert_eq!(next.card.presentation, "next");
    let CardBody::Next {
        record: Some(record),
        ..
    } = &next.body
    else {
        panic!("a next visit: {next:?}")
    };
    assert_eq!(record.name, json!("Ana first"));
    assert!(record.route.starts_with("/o/example.today:visit/"));
    assert_eq!(
        record
            .fields
            .iter()
            .map(|field| (field.label.as_str(), field.value.clone()))
            .collect::<Vec<_>>(),
        [
            ("Start", json!("2026-12-09T09:00:00.000000Z")),
            ("Status", json!("open")),
        ]
    );
    assert_eq!(
        record
            .address
            .as_ref()
            .and_then(|address| address.get("locality")),
        Some(&json!("Lisboa"))
    );
    let value = serde_json::to_value(&next).expect("json");
    assert_eq!(value["presentation"], json!("next"));
    assert_eq!(value["record"]["name"], json!("Ana first"));
    // Bob's next visit is his own, whoever installed the plugin.
    let next = answer(&bob, &plugins, "next_visit").await;
    assert!(
        matches!(&next.body, CardBody::Next { record: Some(record), .. } if record.name == json!("Bob 00"))
    );
    // Carol has none.
    let next = answer(&carol, &plugins, "next_visit").await;
    assert!(matches!(next.body, CardBody::Next { record: None, .. }));

    // --- list: the member's records, as the query orders them --------------
    let mine = answer(&ana, &plugins, "my_visits").await;
    assert_eq!(records(&mine), ["Ana done", "Ana first", "Ana later"]);
    let value = serde_json::to_value(&mine).expect("json");
    assert_eq!(value["records"][0]["fields"][0]["label"], json!("Status"));
    assert_eq!(value["records"][0]["fields"][0]["value"], json!("done"));
    assert!(value["records"][0].get("address").is_none());

    // --- Sharing: lists and counts only hold what the member can open ------
    let all = answer(&ana, &plugins, "all_visits").await;
    assert_eq!(
        records(&all),
        ["Ana done", "Ana first", "Ana later"],
        "Bob's private visits never reach Ana"
    );
    assert_eq!(count(&answer(&ana, &plugins, "open_visits").await), 2);
    assert_eq!(count(&answer(&bob, &plugins, "open_visits").await), 12);
    assert_eq!(count(&answer(&admin, &plugins, "open_visits").await), 14);

    // --- A comparison is counted the same way, as the member -------------
    let open = answer(&ana, &plugins, "open_visits").await;
    assert_eq!(compared(&open), Some(("done".to_owned(), 1)));
    let value = serde_json::to_value(&open).expect("json");
    assert_eq!(value["count"], json!(2));
    assert_eq!(value["compare"], json!({"label": "done", "count": 1}));
    assert_eq!(
        compared(&answer(&bob, &plugins, "open_visits").await),
        Some(("done".to_owned(), 0)),
        "Ana's done visit is private to her"
    );
    assert_eq!(
        compared(&answer(&admin, &plugins, "open_visits").await),
        Some(("done".to_owned(), 1))
    );
    // A card without a comparison answers none.
    assert_eq!(compared(&answer(&dan, &plugins, "notes").await), None);
    let value = serde_json::to_value(answer(&dan, &plugins, "notes").await).expect("json");
    assert!(value.get("compare").is_none());
    // A comparison over a field hidden from the member: the card is missing,
    // never answered without its comparison.
    missing(&ana, &plugins, "example.today:secret_compare").await;
    let secret = answer(&carol, &plugins, "secret_compare").await;
    assert_eq!(count(&secret), 0);
    assert_eq!(compared(&secret), Some(("secret".to_owned(), 0)));
    // --- And at most ten, whatever the query's LIMIT ----------------------
    let all = answer(&bob, &plugins, "all_visits").await;
    assert_eq!(records(&all).len(), 10);
    assert_eq!(records(&all)[0], "Bob 00");
    let all = answer(&admin, &plugins, "all_visits").await;
    assert_eq!(records(&all).len(), 10);
    assert_eq!(records(&all)[0], "Ana done");

    // --- report: the report's rows, as the member may see them ------------
    let report = answer(&ana, &plugins, "by_status").await;
    let CardBody::Report {
        report: shown,
        rows,
        columns,
    } = &report.body
    else {
        panic!("a report: {report:?}")
    };
    assert_eq!(
        (shown.name.as_str(), shown.chart),
        ("Visits by status", "bar")
    );
    assert_eq!(columns.len(), 2);
    let mut counted: Vec<(String, i64)> = rows
        .iter()
        .map(|row| {
            (
                row[&field("status")]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                row["visits"].as_i64().unwrap_or_default(),
            )
        })
        .collect();
    counted.sort();
    assert_eq!(
        counted,
        [("done".to_owned(), 1), ("open".to_owned(), 2)],
        "Ana's own visits only"
    );

    // --- Field-level security: the card is missing, never run without the
    // condition ---------------------------------------------------------------
    missing(&ana, &plugins, "example.today:secret_visits").await;
    missing(&ana, &plugins, "example.today:secrets").await;
    assert!(records(&answer(&carol, &plugins, "secret_visits").await).is_empty());

    // --- Without read on the object, missing --------------------------------
    for card in ["next_visit", "my_visits", "open_visits", "by_status"] {
        missing(&dan, &plugins, &format!("{PLUGIN}:{card}")).await;
    }
    assert_eq!(count(&answer(&dan, &plugins, "notes").await), 1);

    // --- A report card answers at most MAX_REPORT_CARD_ROWS rows -----------
    for index in 0..55 {
        admin
            .create_record(
                NOTE,
                &body(json!({"name": format!("Note {index:02}")})),
                context(),
            )
            .await
            .expect("note");
    }
    let notes = answer(&admin, &plugins, "every_note").await;
    let CardBody::Report { rows, .. } = &notes.body else {
        panic!("a report: {notes:?}")
    };
    assert_eq!(rows.len(), usize::from(MAX_REPORT_CARD_ROWS));
    // A grouped report is capped too: 55 names are 55 groups.
    let groups = answer(&admin, &plugins, "notes_by_name").await;
    let CardBody::Report { rows, .. } = &groups.body else {
        panic!("a report: {groups:?}")
    };
    assert_eq!(rows.len(), usize::from(MAX_REPORT_CARD_ROWS));

    // --- Unknown cards are missing like unusable ones ----------------------
    missing(&ana, &plugins, "example.today:nothing").await;
    missing(&ana, &plugins, "example.other:notes").await;
    missing(&ana, &plugins, "notes").await;
    // A host without reports answers no report card.
    assert!(matches!(
        ana.answer_dashboard_card(&plugins, "example.today:by_status", false)
            .await,
        Err(ObjectError::NotFound)
    ));

    // --- Suspended with its plugin: no cards, none answered ----------------
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspend");
    assert!(admin
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());
    for card in ["next_visit", "open_visits", "by_status", "notes"] {
        missing(&admin, &plugins, &format!("{PLUGIN}:{card}")).await;
    }
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    assert_eq!(count(&answer(&ana, &plugins, "open_visits").await), 2);

    // --- A comparison period: date literals against the clock, in UTC -----
    let now = chrono::Utc::now();
    let day_before = now - chrono::Duration::days(1);
    let stamp = |at: chrono::DateTime<chrono::Utc>| at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    visit(&carol, "Carol now", &stamp(now), "open", Value::Null).await;
    for name in ["Carol before", "Carol before again"] {
        visit(&carol, name, &stamp(day_before), "done", Value::Null).await;
    }
    let periods = answer(&carol, &plugins, "earlier_than_today").await;
    assert_eq!(count(&periods), 1);
    assert_eq!(compared(&periods), Some(("yesterday".to_owned(), 2)));
}
