//! Address fields on every backend (ADR 0041): one structured value per
//! record, each part trimmed and limited, the country an ISO 3166-1
//! alpha-2 code, coordinates both or neither; always indexed per part so
//! queries filter on the locality, region, postcode and country; searched
//! by its text; read by formulas as one line; kept in history; hidden by a
//! field read permission like any other field.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const SITE: &str = "custom:site";
const HOME: &str = "custom:home";
const READ: &str = "sites.address.read";

fn issues(error: ObjectError) -> Vec<(String, &'static str)> {
    match error {
        ObjectError::Validation(issues) => issues
            .into_iter()
            .map(|issue| (issue.field, issue.code))
            .collect(),
        other => panic!("expected a validation error, got {other:?}"),
    }
}

fn request(q: &str) -> QueryRequest {
    QueryRequest {
        q: q.to_owned(),
        ..QueryRequest::default()
    }
}

async fn names(service: &ObjectService, filter: &str) -> Vec<String> {
    let q = format!("SELECT name FROM custom:site WHERE {filter}");
    let mut found: Vec<String> = service
        .query(request(&q))
        .await
        .unwrap_or_else(|error| panic!("{q}: {error:?}"))
        .rows
        .iter()
        .map(|row| row["name"].as_str().unwrap_or_default().to_owned())
        .collect();
    found.sort();
    found
}

async fn query_code(service: &ObjectService, q: &str) -> &'static str {
    match service.query(request(q)).await {
        Err(ObjectError::Validation(issues)) => issues[0].code,
        other => panic!("{q}: expected a validation error, got {other:?}"),
    }
}

/// Text of the addresses the suite writes, which no event, audit entry or
/// change-log entry may carry (ADR 0041; ADR 0015 §5).
pub const PART_TEXTS: [&str; 9] = [
    "Rivoli",
    "75001",
    "EC3N",
    "Tower Hill",
    "48.8606",
    "2.3376",
    "Cottage",
    "Esq",
    "100023336956",
];

/// Whether `text`, one of [`PART_TEXTS`], appears in `row` on its own: not
/// as digits inside a longer number, such as a timestamp's fraction of a
/// second (`…:01.775001319Z` holds `75001`) or an id.
pub fn leaks(row: &str, text: &str) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    row.match_indices(text).any(|(at, _)| {
        !digit(row[..at].chars().next_back()) && !digit(row[at + text.len()..].chars().next())
    })
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    // A part's text counts on its own, not inside a timestamp or an id.
    assert!(!leaks(
        "\"occurred_at\": \"2026-12-21T18:04:01.775001319Z\"",
        "75001"
    ));
    assert!(!leaks("18:04:02.337612Z", "2.3376"));
    assert!(leaks("Rue de Rivoli, Paris 75001, FR", "75001"));
    assert!(leaks("{\"longitude\":2.3376}", "2.3376"));
    assert!(leaks("Rivoli", "Rivoli"));
    let admin = service(
        &store,
        caller(
            tenant,
            Uuid::now_v7(),
            &[
                OBJECTS_MANAGE_PERMISSION,
                RECORDS_MODIFY_ALL_PERMISSION,
                READ,
            ],
            &[],
        ),
    );
    let mut site = object("site", "Site");
    site.track_history = Some(true);
    admin.create_object(site, context()).await.expect("object");

    // --- The field: always indexed, never unique or sized -----------------
    let mut home = field("home", FieldType::Address);
    home.searchable = true;
    home.track_history = true;
    let created = admin
        .create_field(SITE, home, context())
        .await
        .expect("an address");
    assert_eq!(created.field_type, FieldType::Address);
    assert!(created.is_indexed(), "indexed per part");
    assert!(created.searchable, "searched by its text");
    for refused in [
        {
            let mut unique = field("other", FieldType::Address);
            unique.unique = true;
            unique
        },
        {
            let mut long = field("other", FieldType::Address);
            long.max_length = Some(20);
            long
        },
    ] {
        admin
            .create_field(SITE, refused, context())
            .await
            .expect_err("an address is neither unique nor sized");
    }

    // --- Values: trimmed, country in capitals, empty parts dropped --------
    let louvre = admin
        .create_record(
            SITE,
            &body(json!({"name": "Louvre", HOME: {
                "line1": " Rue de Rivoli ",
                "line2": "",
                "locality": "Paris",
                "postcode": "75001",
                "country": "fr",
                "latitude": 48.8606,
                "longitude": 2.3376,
            }})),
            context(),
        )
        .await
        .expect("an address");
    assert_eq!(
        louvre.values[HOME],
        json!({
            "line1": "Rue de Rivoli",
            "locality": "Paris",
            "postcode": "75001",
            "country": "FR",
            "latitude": 48.8606,
            "longitude": 2.3376,
        })
    );
    let tower = admin
        .create_record(
            SITE,
            &body(json!({"name": "Tower", HOME: {
                "line1": "Tower Hill", "locality": "London", "postcode": "EC3N 4AB", "country": "GB",
            }})),
            context(),
        )
        .await
        .expect("an address");
    admin
        .create_record(
            SITE,
            &body(json!({"name": "Lyon", HOME: {"locality": "Lyon", "region": "Rhône", "country": "FR"}})),
            context(),
        )
        .await
        .expect("no postcode");
    let empty = admin
        .create_record(SITE, &body(json!({"name": "Nowhere"})), context())
        .await
        .expect("no address");
    // An object with no part clears the field.
    let cleared = admin
        .update_record(
            SITE,
            &tower.public_id,
            tower.version,
            &body(json!({HOME: {"line1": " "}})),
            context(),
        )
        .await
        .expect("cleared");
    assert!(!cleared.values.contains_key(HOME));
    let tower = admin
        .update_record(
            SITE,
            &tower.public_id,
            cleared.version,
            &body(json!({HOME: {
                "line1": "Tower Hill", "locality": "London", "postcode": "EC3N 4AB", "country": "GB",
            }})),
            context(),
        )
        .await
        .expect("again");

    // --- The change log names the field, never its parts -----------------
    let log = admin
        .list_changes(None, Some(200), Some(SITE))
        .await
        .expect("changes");
    let tower_changes: Vec<&RecordChange> = log
        .changes
        .iter()
        .map(|(_, change)| change)
        .filter(|change| change.public_id == tower.public_id)
        .collect();
    assert!(tower_changes.len() >= 3);
    assert!(tower_changes
        .iter()
        .skip(1)
        .all(|change| change.fields == [HOME.to_owned()]));
    let logged = format!("{:?}", log.changes);
    for text in PART_TEXTS {
        assert!(!leaks(&logged, text), "{text} in the change log");
    }

    // --- Refusals, each with a stable code ---------------------------------
    for (value, code) in [
        (json!("Rue de Rivoli, Paris"), "records.value_type"),
        (json!({"line1": 12}), "records.value_type"),
        (json!({"street": "x"}), "records.address_part_unknown"),
        (
            json!({"line1": "x".repeat(201)}),
            "records.address_part_invalid",
        ),
        (
            json!({"postcode": "x".repeat(21)}),
            "records.address_part_invalid",
        ),
        (
            json!({"locality": "Par\u{0}is"}),
            "records.address_part_invalid",
        ),
        (json!({"country": "UK"}), "records.address_country_invalid"),
        (
            json!({"latitude": 48.0}),
            "records.address_coordinates_invalid",
        ),
        (
            json!({"latitude": 91, "longitude": 0}),
            "records.address_coordinates_invalid",
        ),
    ] {
        let found = issues(
            admin
                .create_record(SITE, &body(json!({"name": "Bad", HOME: value})), context())
                .await
                .expect_err("refused"),
        );
        assert_eq!(found, [(HOME.to_owned(), code)], "{value}");
    }

    // --- Queries on parts, without case ------------------------------------
    assert_eq!(
        names(&admin, "custom:home.locality = 'paris'").await,
        ["Louvre"]
    );
    assert_eq!(
        names(&admin, "custom:home.country = 'fr'").await,
        ["Louvre", "Lyon"]
    );
    assert_eq!(
        names(&admin, "custom:home.postcode IN ('75001', 'ec3n 4ab')").await,
        ["Louvre", "Tower"]
    );
    assert_eq!(
        names(&admin, "custom:home.locality LIKE 'lo%'").await,
        ["Tower"]
    );
    assert_eq!(
        names(&admin, "custom:home.region = 'RHÔNE'").await,
        ["Lyon"]
    );
    // A LIKE pattern is composed as stored values are: a decomposed
    // "Rhô" (o and a combining circumflex) finds the composed "Rhône".
    assert_eq!(
        names(&admin, "custom:home.region LIKE 'Rho\u{0302}%'").await,
        ["Lyon"]
    );
    assert_eq!(
        names(&admin, "custom:home.region LIKE 'rh\u{00F4}n_'").await,
        ["Lyon"]
    );
    // A part's null, and the whole address's.
    assert_eq!(
        names(&admin, "custom:home.postcode = null").await,
        ["Lyon", "Nowhere"]
    );
    assert_eq!(
        names(&admin, "custom:home.postcode != null").await,
        ["Louvre", "Tower"]
    );
    assert_eq!(names(&admin, "custom:home = null").await, ["Nowhere"]);
    assert_eq!(
        names(&admin, "custom:home != null").await,
        ["Louvre", "Lyon", "Tower"]
    );
    assert_eq!(
        names(
            &admin,
            "custom:home.country = 'FR' AND custom:home.locality != 'Paris'"
        )
        .await,
        ["Lyon"]
    );
    for (q, code) in [
        (
            "SELECT name FROM custom:site WHERE custom:home = 'Paris'",
            "query.operator_invalid",
        ),
        (
            "SELECT name FROM custom:site WHERE custom:home.line1 = 'Tower Hill'",
            "query.address_part_not_filterable",
        ),
        (
            "SELECT name FROM custom:site WHERE custom:home.city = 'Paris'",
            "query.address_part_unknown",
        ),
        (
            "SELECT name FROM custom:site WHERE custom:home.postcode > '7'",
            "query.operator_invalid",
        ),
        (
            "SELECT name FROM custom:site WHERE custom:home.country = 1",
            "query.value_invalid",
        ),
        (
            "SELECT custom:home.locality FROM custom:site",
            "query.address_part_unsupported",
        ),
        (
            "SELECT name FROM custom:site ORDER BY custom:home",
            "query.sort_invalid",
        ),
    ] {
        assert_eq!(query_code(&admin, q).await, code, "{q}");
    }
    // The whole address is selected as stored.
    let selected = admin
        .query(request(
            "SELECT name, custom:home FROM custom:site WHERE custom:home.locality = 'Paris'",
        ))
        .await
        .expect("select");
    assert_eq!(selected.rows[0][HOME], louvre.values[HOME]);

    // --- An address of street lines or coordinates alone is an address -----
    // None of its parts is indexed, yet it is not null; and no part filter
    // finds it.
    for (name, value) in [
        ("Pier", json!({"line1": "Pier Head"})),
        ("Buoy", json!({"latitude": 10.5, "longitude": -20.25})),
    ] {
        let record = admin
            .create_record(SITE, &body(json!({"name": name, HOME: value})), context())
            .await
            .expect("an address without an indexed part");
        assert_eq!(
            names(&admin, "custom:home = null").await,
            ["Nowhere"],
            "{name}"
        );
        assert_eq!(
            names(&admin, "custom:home != null").await,
            ["Louvre", "Lyon", "Tower", name]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>(),
            "{name}"
        );
        for part in ["locality", "region", "postcode", "country"] {
            let found = names(&admin, &format!("custom:home.{part} != null")).await;
            assert!(!found.contains(&name.to_owned()), "{part}: {found:?}");
            let found = names(&admin, &format!("custom:home.{part} LIKE '%'")).await;
            assert!(!found.contains(&name.to_owned()), "{part} LIKE: {found:?}");
            let found = names(&admin, &format!("custom:home.{part} = null")).await;
            assert!(found.contains(&name.to_owned()), "{part} = null: {found:?}");
        }
        admin
            .delete_record(SITE, &record.public_id, record.version, context())
            .await
            .expect("deleted");
    }

    // --- The door: building, unit, floor and a property reference ----------
    // ADR 0053 §3 and §4: kept as written, never filtered on, searched by
    // their text, and a reference only with its type and by its rule.
    let cottage = admin
        .create_record(
            SITE,
            &body(json!({"name": "Door", HOME: {
                "unit": " Flat 2 ",
                "floor": "",
                "building": "Rose Cottage",
                "line1": "12 High Street",
                "locality": "Ambleside",
                "postcode": "LA22 0AA",
                "country": "gb",
                "reference_type": "uprn",
                "reference": " 100023336956 ",
            }})),
            context(),
        )
        .await
        .expect("an address with its door");
    assert_eq!(
        cottage.values[HOME],
        json!({
            "unit": "Flat 2",
            "building": "Rose Cottage",
            "line1": "12 High Street",
            "locality": "Ambleside",
            "postcode": "LA22 0AA",
            "country": "GB",
            "reference_type": "uprn",
            "reference": "100023336956",
        })
    );
    let read = admin
        .get_record(SITE, &cottage.public_id, false)
        .await
        .expect("read");
    assert_eq!(
        read.values[HOME], cottage.values[HOME],
        "stored as answered"
    );
    assert_eq!(
        names(&admin, "custom:home.postcode = 'la22 0aa'").await,
        ["Door"]
    );
    for part in ["building", "unit", "floor"] {
        assert_eq!(
            query_code(
                &admin,
                &format!("SELECT name FROM custom:site WHERE custom:home.{part} = 'x'")
            )
            .await,
            "query.address_part_not_filterable",
            "{part}"
        );
    }
    for key in ["reference", "reference_type"] {
        assert_eq!(
            query_code(
                &admin,
                &format!("SELECT name FROM custom:site WHERE custom:home.{key} = 'x'")
            )
            .await,
            "query.address_part_unknown",
            "{key}"
        );
    }
    let found = |q: &'static str| {
        let admin = &admin;
        async move {
            admin
                .search(SearchRequest {
                    q: q.into(),
                    ..SearchRequest::default()
                })
                .await
                .expect("search")
                .into_iter()
                .flat_map(|group| group.records.into_iter().map(|hit| hit.name))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(found("rose").await, ["Door"], "the building's name");
    assert!(
        found("100023336956").await.is_empty(),
        "never the reference"
    );
    // A street-first address keeps its floor and side.
    let flores = admin
        .update_record(
            SITE,
            &cottage.public_id,
            cottage.version,
            &body(json!({HOME: {
                "line1": "Rua das Flores 12", "floor": "3.º", "unit": "Esq",
                "postcode": "1100-148", "locality": "Lisboa", "country": "PT",
            }})),
            context(),
        )
        .await
        .expect("edited");
    assert_eq!(
        flores.values[HOME],
        json!({
            "line1": "Rua das Flores 12", "floor": "3.º", "unit": "Esq",
            "postcode": "1100-148", "locality": "Lisboa", "country": "PT",
        }),
        "the whole value is replaced: the reference went with the old door"
    );
    for (value, code) in [
        (
            json!({"building": "x".repeat(101)}),
            "records.address_part_invalid",
        ),
        (
            json!({"unit": "x".repeat(51)}),
            "records.address_part_invalid",
        ),
        (
            json!({"floor": "x".repeat(21)}),
            "records.address_part_invalid",
        ),
        (
            json!({"unit": "B\u{202E}2"}),
            "records.address_part_invalid",
        ),
        (
            json!({"line1": "x", "reference": "100023336956"}),
            "records.address_reference_invalid",
        ),
        (
            json!({"line1": "x", "reference_type": "uprn"}),
            "records.address_reference_invalid",
        ),
        (
            json!({"line1": "x", "reference_type": "parcel", "reference": "1"}),
            "records.address_reference_invalid",
        ),
        (
            json!({"line1": "x", "reference_type": "uprn", "reference": "1234567890123"}),
            "records.address_reference_invalid",
        ),
        (
            json!({"line1": "12 High Street", "reference_type": "uprn", "reference": "12A"}),
            "records.address_reference_invalid",
        ),
        // A reference with no text part names no address.
        (
            json!({"reference_type": "uprn", "reference": "100023336956"}),
            "records.address_reference_invalid",
        ),
        (
            json!({"latitude": 54.4, "longitude": -2.9, "reference_type": "uprn", "reference": "1"}),
            "records.address_reference_invalid",
        ),
        // A UPRN is the United Kingdom's.
        (
            json!({"line1": "Rua das Flores 12", "country": "PT", "reference_type": "uprn", "reference": "1"}),
            "records.address_reference_invalid",
        ),
        // The type is exact.
        (
            json!({"line1": "12 High Street", "reference_type": " uprn ", "reference": "1"}),
            "records.address_reference_invalid",
        ),
    ] {
        let refused = issues(
            admin
                .update_record(
                    SITE,
                    &cottage.public_id,
                    flores.version,
                    &body(json!({HOME: value})),
                    context(),
                )
                .await
                .expect_err("refused"),
        );
        assert_eq!(refused, [(HOME.to_owned(), code)], "{value}");
    }
    admin
        .delete_record(SITE, &cottage.public_id, flores.version, context())
        .await
        .expect("deleted");

    // --- Search reads its text, never its coordinates ----------------------
    let hits = |q: &'static str| {
        let admin = &admin;
        async move {
            admin
                .search(SearchRequest {
                    q: q.into(),
                    ..SearchRequest::default()
                })
                .await
                .expect("search")
                .into_iter()
                .flat_map(|group| group.records.into_iter().map(|hit| hit.name))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(hits("rivoli").await, ["Louvre"]);
    assert_eq!(hits("ec3n").await, ["Tower"]);
    assert!(hits("48.8606").await.is_empty());

    // --- Formulas read the address as one line -----------------------------
    let mut in_paris = field("in_paris", FieldType::Formula);
    in_paris.formula = Some(format!("CONTAINS({HOME}, 'Paris')"));
    in_paris.formula_type = Some(FieldType::Boolean);
    admin
        .create_field(SITE, in_paris, context())
        .await
        .expect("a formula over an address");
    let mut line = field("line", FieldType::Formula);
    line.formula = Some(format!("IF(ISBLANK({HOME}), 'none', {HOME})"));
    line.formula_type = Some(FieldType::Text);
    admin
        .create_field(SITE, line, context())
        .await
        .expect("a formula over an address");
    for (record, paris, text) in [
        (&louvre, true, "Rue de Rivoli, Paris 75001, FR"),
        (&tower, false, "Tower Hill, London EC3N 4AB, GB"),
        (&empty, false, "none"),
    ] {
        let read = admin
            .get_record(SITE, &record.public_id, false)
            .await
            .expect("record");
        assert_eq!(
            read.values["custom:in_paris"],
            json!(paris),
            "{}",
            read.name
        );
        assert_eq!(read.values["custom:line"], json!(text), "{}", read.name);
    }

    // --- No published event reads an address --------------------------------
    // Events and the outbox carry ids and field names only (ADR 0038): a
    // published value that reads the address, directly or through a formula
    // field, is refused when the automation is saved.
    for formula in [
        HOME.to_owned(),
        format!("UPPER({HOME})"),
        format!("IF(ISBLANK({HOME}), 'none', 'some')"),
        "custom:line".to_owned(),
        "custom:in_paris".to_owned(),
        "IF(custom:in_paris, 'paris', 'elsewhere')".to_owned(),
    ] {
        let input: CreateAutomation = serde_json::from_value(json!({
            "name": "leak", "trigger": "create_or_update", "timing": "after_save",
            "actions": [{"type": "publish_event", "event": "site_saved",
                         "values": [{"field": "where", "formula": formula}]}]}))
        .expect("automation");
        let found = issues(
            admin
                .create_automation(SITE, input, context())
                .await
                .expect_err("an address is not publishable"),
        );
        assert_eq!(
            found,
            [(
                "actions[0].values[0].formula".to_owned(),
                "automations.field_not_publishable"
            )],
            "{formula}"
        );
    }
    // A published value that reads no address is accepted, and fires.
    let saved: CreateAutomation = serde_json::from_value(json!({
        "name": "saved", "trigger": "create_or_update", "timing": "after_save",
        "actions": [{"type": "publish_event", "event": "site_saved",
                     "values": [{"field": "saved", "formula": "TRUE"}]}]}))
    .expect("automation");
    admin
        .create_automation(SITE, saved, context())
        .await
        .expect("an event without an address");
    // A write after the formula fields exist, so the outbox and change log
    // the backends check hold a record whose formulas read the address.
    let louvre = admin
        .update_record(
            SITE,
            &louvre.public_id,
            louvre.version,
            &body(json!({HOME: {
                "line1": "99 Rue de Rivoli", "locality": "Paris", "postcode": "75001",
                "country": "FR", "latitude": 48.8606, "longitude": 2.3376,
            }})),
            context(),
        )
        .await
        .expect("updated");
    let read = admin
        .get_record(SITE, &louvre.public_id, false)
        .await
        .expect("record");
    assert_eq!(
        read.values["custom:line"],
        json!("99 Rue de Rivoli, Paris 75001, FR")
    );

    // --- History keeps the old and new value -------------------------------
    let (history, _) = admin
        .record_history(SITE, &tower.public_id, None, None)
        .await
        .expect("history");
    let changed: Vec<(Option<Value>, Option<Value>)> = history
        .entries
        .iter()
        .filter(|entry| entry.field.as_deref() == Some(HOME))
        .map(|entry| (entry.old_value.clone(), entry.new_value.clone()))
        .collect();
    assert!(
        changed
            .iter()
            .any(|(old, new)| old.is_none() && new.as_ref() == Some(&tower.values[HOME])),
        "{changed:?}"
    );
    assert!(
        changed
            .iter()
            .any(|(old, new)| old.as_ref() == Some(&tower.values[HOME]) && new.is_none()),
        "{changed:?}"
    );

    // --- A read permission hides the address and its parts ----------------
    admin
        .update_field(
            SITE,
            HOME,
            serde_json::from_value(
                json!({"expected_version": created.version, "read_permission": READ}),
            )
            .expect("change"),
            context(),
        )
        .await
        .expect("read permission");
    let staff = service(
        &store,
        caller(
            tenant,
            Uuid::now_v7(),
            &[RECORDS_MODIFY_ALL_PERMISSION],
            &[],
        ),
    );
    let seen = staff
        .get_record(SITE, &louvre.public_id, false)
        .await
        .expect("record");
    assert!(!seen.values.contains_key(HOME), "hidden");
    assert_eq!(
        query_code(
            &staff,
            "SELECT name FROM custom:site WHERE custom:home.locality = 'Paris'"
        )
        .await,
        "query.field_unknown"
    );
    assert_eq!(
        names(&admin, "custom:home.locality = 'Paris'").await,
        ["Louvre"],
        "a member with the permission still filters"
    );
}

/// A device's replica (ADR 0024 §3) stores an address the server sends as
/// it is, and filters on its parts locally.
pub async fn replica(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let member = caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]);
    let replica = service(&store, member).with_replica();
    let site = replica
        .create_object(object("site", "Site"), context())
        .await
        .expect("object");
    replica
        .create_field(SITE, field("home", FieldType::Address), context())
        .await
        .expect("an address");
    let public_id = platform_id::PublicId::new(&site.key_prefix, 41)
        .expect("id")
        .as_str()
        .to_owned();
    let at = chrono::Utc::now();
    let address = json!({
        "line1": "1 Infinite Loop", "locality": "Cupertino", "region": "CA",
        "postcode": "95014", "country": "US", "latitude": 37.3318, "longitude": -122.0312,
        "building": "Campus", "unit": "Suite 4", "floor": "2",
    });
    let remote = RemoteRecord {
        public_id: public_id.clone(),
        name: "Campus".into(),
        notes: None,
        owner_id: None,
        values: body(json!({HOME: address})),
        version: 3,
        created_at: at,
        created_by: None,
        updated_at: at,
        updated_by: None,
        touched_at: at,
        archived_at: None,
        deleted_at: None,
        deleted_by: None,
    };
    replica
        .apply_remote(SITE, &remote, None)
        .await
        .expect("applied");
    let stored = replica
        .get_record(SITE, &public_id, false)
        .await
        .expect("stored");
    assert_eq!(stored.values[HOME], address, "kept as the server sent it");
    assert_eq!(
        names(
            &replica,
            "custom:home.locality = 'cupertino' AND custom:home.country = 'US'"
        )
        .await,
        ["Campus"]
    );
    // The member's edit is validated on the device as on the server.
    let error = replica
        .update_record(
            SITE,
            &public_id,
            stored.version,
            &body(json!({HOME: {"country": "USA"}})),
            context(),
        )
        .await
        .expect_err("refused");
    assert_eq!(
        issues(error),
        [(HOME.to_owned(), "records.address_country_invalid")]
    );
    let error = replica
        .update_record(
            SITE,
            &public_id,
            stored.version,
            &body(json!({HOME: {"line1": "1 Infinite Loop", "country": "US", "reference_type": "uprn", "reference": "100023336956"}})),
            context(),
        )
        .await
        .expect_err("refused");
    assert_eq!(
        issues(error),
        [(HOME.to_owned(), "records.address_reference_invalid")]
    );
    let edited = replica
        .update_record(
            SITE,
            &public_id,
            stored.version,
            &body(json!({HOME: {"line1": "One Apple Park Way", "unit": " Suite 5 ", "locality": "Cupertino", "country": "us"}})),
            context(),
        )
        .await
        .expect("edited");
    assert_eq!(
        edited.values[HOME],
        json!({"line1": "One Apple Park Way", "unit": "Suite 5", "locality": "Cupertino", "country": "US"})
    );
    assert_eq!(
        names(&replica, "custom:home.postcode = null").await,
        ["Campus"]
    );
}
