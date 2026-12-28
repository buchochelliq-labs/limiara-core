//! Records on a map on every backend (ADR 0041 §10): a list card's map
//! gives each record's address, times, status and fields through a lookup
//! as the member reads them, and `record_places` names and places only the
//! records the member can open, at the coordinates they can read and that
//! were saved, never at a guess.

use super::field_service::field_service;
use super::{body, caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::record_places::{AddressPath, RecordPlace};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const ADDRESS: &str = "platform.fieldservice:address";
const CARD: &str = "platform.fieldservice:todays_visits";
const GUARD: &str = "platform.fieldservice.guarded.read";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

/// Field Service with `name` of `object` behind a permission nobody has.
fn hiding(object: &str, name: &str) -> Manifest {
    let mut manifest = field_service();
    manifest.permissions.push(plugin_contract::PermissionDecl {
        id: GUARD.to_owned(),
        description: "Read a guarded field".to_owned(),
    });
    manifest
        .objects
        .iter_mut()
        .find(|decl| decl.name == object)
        .and_then(|decl| decl.fields.iter_mut().find(|field| field.name == name))
        .expect("the field")
        .read_permission = Some(GUARD.to_owned());
    manifest
}

async fn card(member: &ObjectService, plugins: &[&Manifest]) -> Value {
    serde_json::to_value(
        member
            .answer_dashboard_card_with_map(plugins, CARD, true)
            .await
            .expect("the card"),
    )
    .expect("json")
}

async fn places(member: &ObjectService, ids: &[&str]) -> Vec<RecordPlace> {
    let ids: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    member
        .record_places(VISIT, ADDRESS, &ids)
        .await
        .expect("places")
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
    let install = |manifest: Manifest| {
        let installer = installer.clone();
        async move {
            installer
                .install_plugin_objects(&manifest, context())
                .await
                .expect("install");
        }
    };
    install(field_service()).await;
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
    let ben = service(&store, caller(tenant, Uuid::now_v7(), &[], &[technician]));
    let nobody = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));

    let job = office
        .create_record(
            JOB,
            &body(json!({"name": "Boiler job", field("client_name"): "João Ferreira"})),
            context(),
        )
        .await
        .expect("job");
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let visit = |member: &ObjectService, name: &str, hour: u32, address: Value| {
        let member = member.clone();
        let values = json!({
            "name": name,
            field("job"): job.public_id,
            field("scheduled_start"): format!("{today}T{hour:02}:00:00Z"),
            field("scheduled_end"): format!("{today}T{hour:02}:45:00Z"),
            ADDRESS: address,
        });
        async move {
            member
                .create_record(VISIT, &body(values), context())
                .await
                .expect("visit")
        }
    };
    let placed = json!({"line1": "Rua Garrett 45", "locality": "Lisboa", "country": "PT",
                        "latitude": 38.7106, "longitude": -9.1423});
    let unplaced = json!({"line1": "Rua sem ponto", "locality": "Lisboa", "country": "PT"});
    let first = visit(&ana, "Boiler service", 9, placed.clone()).await;
    let second = visit(&ana, "Quote", 11, unplaced).await;
    let third = visit(&ana, "Survey", 13, Value::Null).await;
    let bens = visit(&ben, "Ben's own", 10, placed).await;

    // --- The card: its records in the order of the day, with what a map
    // and its list need of each -------------------------------------------
    let answer = card(&ana, &plugins).await;
    assert_eq!(
        answer["map"],
        json!({
            "object": VISIT,
            // Its own address, or else its job's (`job_customer`): a key
            // the page hands back as it is.
            "address": format!("{ADDRESS}|{PLUGIN}:job>{PLUGIN}:site_address"),
            "starts": field("scheduled_start"),
            "ends": field("scheduled_end"),
            "status": field("status"),
        })
    );
    // A host without a map is answered the plain list, nothing beside it.
    let plain = serde_json::to_value(
        ana.answer_dashboard_card(&plugins, CARD, true)
            .await
            .expect("the plain card"),
    )
    .expect("json");
    assert_eq!(
        plain["records"].as_array().map(Vec::len),
        Some(answer["records"].as_array().expect("records").len())
    );
    assert!(plain.get("map").is_none());
    for record in plain["records"].as_array().expect("records") {
        for key in ["map", "address", "through"] {
            assert!(record.get(key).is_none(), "{key} without a map");
        }
    }
    let records = answer["records"].as_array().expect("records");
    let ids: Vec<_> = records.iter().map(|record| &record["id"]).collect();
    assert_eq!(ids, [&first.public_id, &second.public_id, &third.public_id]);
    assert_eq!(records[0]["address"]["line1"], json!("Rua Garrett 45"));
    assert_eq!(
        records[0]["map"],
        json!({
            "starts": format!("{today}T09:00:00.000000Z"),
            "ends": format!("{today}T09:45:00.000000Z"),
            "status": "scheduled",
        })
    );
    assert_eq!(records[0]["through"][0]["value"], json!("João Ferreira"));
    assert!(records[2].get("address").is_none());
    // The fields the card shows are those it declares, as before.
    assert_eq!(records[0]["fields"].as_array().map(Vec::len), Some(2));

    // --- Where they are: only what Ana can open, in the order asked -------
    let all = [
        second.public_id.as_str(),
        first.public_id.as_str(),
        bens.public_id.as_str(),
        "vis_nothing",
        third.public_id.as_str(),
    ];
    let place = |record: &Record, at| RecordPlace {
        record: record.public_id.clone(),
        name: record.name.clone(),
        path: AddressPath::own(ADDRESS),
        at,
        address: record.values.get(ADDRESS).cloned(),
    };
    assert_eq!(
        places(&ana, &all).await,
        [
            place(&second, None),
            place(&first, Some((38.7106, -9.1423))),
            place(&third, None),
        ]
    );
    for (object, address) in [
        (VISIT, field("status")),
        (VISIT, field("nothing")),
        ("example.none:thing", ADDRESS.to_owned()),
    ] {
        assert!(matches!(
            ana.record_places(object, &address, std::slice::from_ref(&first.public_id))
                .await,
            Err(ObjectError::NotFound)
        ));
    }
    // A member who cannot read the object learns no more than that.
    assert!(matches!(
        nobody
            .record_places(VISIT, ADDRESS, std::slice::from_ref(&first.public_id))
            .await,
        Err(ObjectError::NotFound)
    ));

    // --- One record's address, for a device that looks its text up ---------
    let own = AddressPath::own(ADDRESS);
    let through = AddressPath {
        through: Some(field("job")),
        field: field("site_address"),
    };
    assert_eq!(AddressPath::from_key(&through.key()), through);
    assert_eq!(AddressPath::from_key(&own.key()), own);
    let noon = |days: i64| {
        let day = chrono::Utc::now().date_naive() + chrono::Duration::days(days);
        day.and_hms_opt(12, 0, 0).expect("noon").and_utc()
    };
    let address = |member: &ObjectService, record: &Record, path: &AddressPath, now, days| {
        let (member, id, path, manifest) = (
            member.clone(),
            record.public_id.clone(),
            path.clone(),
            field_service(),
        );
        async move {
            member
                .record_address(&[&manifest], VISIT, &id, &path, now, days)
                .await
                .expect("the address")
        }
    };
    let found = address(&ana, &second, &own, noon(0), 7)
        .await
        .expect("hers");
    assert_eq!(found.address["line1"], json!("Rua sem ponto"));
    assert_eq!((found.at(), found.coming), (None, true));
    // Saved coordinates come with it.
    let at = address(&ana, &first, &own, noon(0), 7).await.expect("hers");
    assert_eq!(at.at(), Some((38.7106, -9.1423)));
    // Not another member's, nor one without an address.
    assert_eq!(address(&ana, &bens, &own, noon(0), 7).await, None);
    assert_eq!(address(&ana, &third, &own, noon(0), 7).await, None);
    assert_eq!(address(&nobody, &second, &own, noon(0), 7).await, None);
    // The coming days only: neither yesterday's nor one further ahead.
    for (now, days, coming) in [
        (noon(1), 7, false),
        (noon(-6), 7, true),
        (noon(-7), 7, false),
        (noon(0), 1, true),
    ] {
        let read = address(&ana, &second, &own, now, days).await.expect("hers");
        assert_eq!(
            (read.coming, read.finished_of_today),
            (coming, false),
            "{now} {days}"
        );
    }
    // Through the record it points at.
    assert_eq!(address(&ana, &second, &through, noon(0), 7).await, None);
    let sited = office
        .update_record(
            JOB,
            &job.public_id,
            job.version,
            &body(
                json!({field("site_address"): {"line1": "Rua do Local 1", "locality": "Lisboa"}}),
            ),
            context(),
        )
        .await
        .expect("a site");
    assert_eq!(sited.public_id, job.public_id);
    let site = address(&ana, &third, &through, noon(0), 7)
        .await
        .expect("the site");
    assert_eq!(site.address["line1"], json!("Rua do Local 1"));
    // Only while the visit's own is empty, and only as the plugin declares.
    assert_eq!(address(&ana, &second, &through, noon(0), 7).await, None);
    // Nor another address field of its own that no map or prompt declares.
    office
        .create_field(
            VISIT,
            super::field("parking", FieldType::Address),
            context(),
        )
        .await
        .expect("parking");
    let parked = body(json!({"custom:parking": {"line1": "Rua do Estacionamento 1"}}));
    let second = office
        .update_record(VISIT, &second.public_id, second.version, &parked, context())
        .await
        .expect("parked");
    let parking = AddressPath::own("custom:parking");
    assert_eq!(address(&ana, &second, &parking, noon(0), 7).await, None);
    let undeclared = AddressPath {
        through: Some(field("customer")),
        field: field("site_address"),
    };
    assert_eq!(address(&ana, &third, &undeclared, noon(0), 7).await, None);
    for odd in ["", ">", "a|b>c", "a>b>c"] {
        let odd = AddressPath::from_key(odd);
        assert_eq!(address(&ana, &third, &odd, noon(0), 7).await, None);
    }
    // Finished: not of the coming days any more, and told apart only on its
    // own day.
    let finished = office
        .update_record(
            VISIT,
            &second.public_id,
            second.version,
            &body(json!({field("status"): "cancelled"})),
            context(),
        )
        .await
        .expect("cancelled");
    for (now, today) in [(noon(0), true), (noon(1), false), (noon(-1), false)] {
        let over = address(&ana, &finished, &own, now, 7).await.expect("hers");
        assert_eq!(
            (over.coming, over.finished_of_today),
            (false, today),
            "{now}"
        );
    }

    // --- Field-level security ----------------------------------------------
    // An address she may not read: the card stays and has no map, and no
    // record is placed.
    install(hiding("visit", "address")).await;
    let hidden = card(&ana, &plugins).await;
    assert!(hidden.get("map").is_none());
    for record in hidden["records"].as_array().expect("records") {
        for key in ["map", "address", "through"] {
            assert!(record.get(key).is_none(), "{key}");
        }
    }
    assert!(matches!(
        ana.record_places(VISIT, ADDRESS, std::slice::from_ref(&first.public_id))
            .await,
        Err(ObjectError::NotFound)
    ));
    assert_eq!(address(&ana, &second, &own, noon(0), 7).await, None);
    // Nor does the job's stand in for one she may not read.
    assert_eq!(address(&ana, &third, &through, noon(0), 7).await, None);
    install(hiding("job", "site_address")).await;
    assert_eq!(address(&ana, &third, &through, noon(0), 7).await, None);
    // When it is or how far along is not hers to read: it is not a coming
    // one, whatever it holds.
    for name in ["status", "scheduled_start"] {
        install(hiding("visit", name)).await;
        let read = address(&ana, &third, &through, noon(0), 7).await;
        let read = read.expect("the site");
        assert!(!read.coming && !read.finished_of_today, "{name}");
    }
    // An end she may not read is left out, and so is the client.
    install(hiding("visit", "scheduled_end")).await;
    let open_ended = card(&ana, &plugins).await;
    assert!(open_ended["map"].get("ends").is_none());
    assert!(open_ended["records"][0]["map"].get("ends").is_none());
    for (object, name) in [("job", "client_name"), ("visit", "job")] {
        install(hiding(object, name)).await;
        let nameless = card(&ana, &plugins).await;
        assert_eq!(nameless["map"]["object"], json!(VISIT), "{name}");
        assert!(nameless["records"][0].get("through").is_none(), "{name}");
    }
    install(field_service()).await;

    // --- Deleted: it leaves both ----------------------------------------
    ana.delete_record(VISIT, &first.public_id, first.version, context())
        .await
        .ok();
    office
        .delete_record(VISIT, &first.public_id, first.version, context())
        .await
        .ok();
    assert_eq!(
        places(&ana, &[&first.public_id, &third.public_id]).await,
        [place(&third, None)]
    );
}
