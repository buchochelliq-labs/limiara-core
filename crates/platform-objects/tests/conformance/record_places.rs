//! Where records are, on every backend (ADR 0041 §10, ADR 0046 §4.4): a
//! map's records are named and placed only where the member can open them
//! and read their address, at the coordinates saved with it; the way to one
//! leads to that same address; and a device that looks an address up is
//! given the ones the plugin declares, with whether the record is to come.

use super::sample_plugin::*;
use super::{context, field};
use chrono::{DateTime, Utc};
use platform_objects::record_places::{AddressPath, RecordAddress, RecordPlace};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const HOME: (f64, f64) = (38.7223, -9.1393);
const SHOP: (f64, f64) = (38.7101, -9.1427);

fn home() -> AddressPath {
    AddressPath {
        through: Some(own("recipient")),
        field: own("home_address"),
    }
}

fn shop() -> AddressPath {
    AddressPath::own(own("address"))
}

/// The address a map of deliveries asks for: a delivery's own, else its
/// recipient's.
fn mapped() -> String {
    format!("{}|{}", shop().key(), home().key())
}

async fn due(
    member: &ObjectService,
    name: &str,
    at: DateTime<Utc>,
    recipient: &Record,
    address: Value,
) -> Record {
    let values = json!({
        "name": name,
        own("recipient"): recipient.public_id,
        own("due_at"): at.to_rfc3339(),
        own("address"): address,
    });
    create(member, DELIVERY, values).await
}

async fn try_places(
    member: &ObjectService,
    object: &str,
    address: &str,
    records: &[&Record],
) -> Result<Vec<RecordPlace>, ObjectError> {
    let ids: Vec<_> = records.iter().map(|r| r.public_id.clone()).collect();
    member.record_places(object, address, &ids).await
}

async fn places(member: &ObjectService, records: &[&Record]) -> Vec<RecordPlace> {
    try_places(member, DELIVERY, &mapped(), records)
        .await
        .expect("places")
}

async fn leads_to(member: &ObjectService, record: &Record) -> Option<(AddressPath, Value)> {
    member
        .record_destination(DELIVERY, &mapped(), &record.public_id)
        .await
        .expect("a destination")
}

/// The record's address at `path`, `days` from `now` on being to come.
async fn looked_up(
    member: &ObjectService,
    record: &Record,
    path: &AddressPath,
    (now, days): (DateTime<Utc>, i64),
) -> Option<RecordAddress> {
    member
        .record_address(
            &[&deliveries()],
            DELIVERY,
            &record.public_id,
            path,
            now,
            days,
        )
        .await
        .expect("an address")
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let noon = here.noon(0);
    let week = (noon, 7);
    let rosa = json!({"name": "Rosa", own("home_address"): address("Rua do Lar 1", Some(HOME))});
    let rosa = here.recipient(rosa).await;
    let rui = here.recipient(json!({"name": "Rui"})).await;
    let shop_address = address("Rua da Loja 2", Some(SHOP));
    let at_shop = due(&here.ana, "At a shop", noon, &rosa, shop_address.clone()).await;
    let at_home = due(&here.ana, "At home", noon, &rosa, Value::Null).await;
    let vague = due(
        &here.ana,
        "Vague",
        noon,
        &rosa,
        address("Rua sem ponto", None),
    )
    .await;
    let nowhere = due(&here.ana, "Nowhere", noon, &rui, Value::Null).await;
    // One whose owner may not read deliveries.
    let nobodys = due(&here.office, "Nobody's", noon, &rosa, shop_address.clone()).await;
    let nobodys = here.hand_to(&here.nobody, &nobodys).await;
    let bens = due(&here.ben, "Ben's", noon, &rosa, shop_address.clone()).await;
    // Public ids are counted in each workspace: this one has the id of the
    // first delivery here.
    let there = here.beside(other).await;
    let abroad = there.recipient(json!({"name": "Abroad"})).await;
    let theirs = due(&there.ana, "Theirs", noon, &abroad, Value::Null).await;
    assert_eq!(theirs.public_id, at_shop.public_id);

    // The key is the one the plugin's own card gives its map.
    let card = here
        .ana
        .answer_dashboard_card_with_map(&[&deliveries()], &own("todays_deliveries"), true)
        .await
        .expect("the card");
    let card = serde_json::to_value(card).expect("json");
    assert_eq!(card["map"]["address"], json!(mapped()));

    // --- On a map: in the order asked, and only hers --------------------------
    let place = |record: &Record, path: AddressPath, at, line: Option<&str>| {
        let address = line.map(|line| address(line, at));
        RecordPlace {
            record: record.public_id.clone(),
            name: record.name.clone(),
            path,
            at,
            address,
        }
    };
    let asked = [&vague, &bens, &at_home, &nowhere, &at_shop];
    let found = places(&here.ana, &asked).await;
    assert_eq!(
        found,
        [
            // Its own wins, though only the recipient's has coordinates.
            place(&vague, shop(), None, Some("Rua sem ponto")),
            place(&at_home, home(), Some(HOME), Some("Rua do Lar 1")),
            place(&nowhere, shop(), None, None),
            place(&at_shop, shop(), Some(SHOP), Some("Rua da Loja 2")),
        ]
    );
    // The same Ana, asking the same in the other workspace, is told of the
    // one there.
    assert_eq!(
        places(&there.ana, &asked).await,
        [place(&theirs, shop(), None, None)]
    );
    let not_found = |result: Result<Vec<RecordPlace>, ObjectError>| {
        assert!(matches!(result, Err(ObjectError::NotFound)), "{result:?}");
    };
    for (object, address) in [
        (DELIVERY, own("contact_name")),
        (DELIVERY, own("nothing")),
        ("example.none:thing", mapped()),
    ] {
        not_found(try_places(&here.ana, object, &address, &[&at_shop]).await);
    }
    not_found(try_places(&here.nobody, DELIVERY, &mapped(), &[&nobodys]).await);

    // --- The way to one: the address its map places it at ---------------------
    let to_home = Some((home(), address("Rua do Lar 1", Some(HOME))));
    assert_eq!(leads_to(&here.ana, &at_home).await, to_home);
    assert_eq!(
        leads_to(&here.ana, &vague).await,
        Some((shop(), address("Rua sem ponto", None)))
    );
    assert_eq!(leads_to(&here.ana, &nowhere).await, None);
    assert_eq!(leads_to(&here.ana, &bens).await, None);
    assert_eq!(leads_to(&there.ana, &at_shop).await, None);
    assert_eq!(leads_to(&here.nobody, &nobodys).await, None);

    // --- One address, for a device that looks it up ---------------------------
    let found = looked_up(&here.ana, &vague, &shop(), week).await;
    let found = found.expect("hers");
    assert_eq!(found.address["line1"], json!("Rua sem ponto"));
    assert_eq!((found.at(), found.coming), (None, true));
    let found = looked_up(&here.ana, &at_home, &home(), week).await;
    assert_eq!(found.expect("hers").at(), Some(HOME));
    // The recipient's only while its own is empty, and no one else's.
    assert_eq!(looked_up(&here.ana, &vague, &home(), week).await, None);
    assert_eq!(looked_up(&here.ana, &nowhere, &shop(), week).await, None);
    assert_eq!(looked_up(&here.ana, &bens, &shop(), week).await, None);
    assert_eq!(looked_up(&there.ana, &at_shop, &shop(), week).await, None);
    assert_eq!(looked_up(&here.nobody, &nobodys, &shop(), week).await, None);
    // Nor an address the plugin declares for no map and no prompt.
    here.office
        .create_field(DELIVERY, field("parking", FieldType::Address), context())
        .await
        .expect("parking");
    let parked = json!({"custom:parking": address("Rua do Parque 3", None)});
    let vague = here.change(DELIVERY, &vague, parked).await;
    let parking = AddressPath::own("custom:parking");
    assert_eq!(looked_up(&here.ana, &vague, &parking, week).await, None);
    // To come: from today, for as many days as were asked about.
    for (when, coming) in [
        ((here.noon(1), 7), false),
        ((here.noon(0), 1), true),
        ((here.noon(-6), 7), true),
        ((here.noon(-7), 7), false),
    ] {
        let found = looked_up(&here.ana, &vague, &shop(), when).await;
        let found = found.expect("hers");
        assert_eq!(
            (found.coming, found.finished_of_today),
            (coming, false),
            "{when:?}"
        );
    }
    let over = json!({own("status"): "called_off"});
    let vague = here.change(DELIVERY, &vague, over).await;
    for (now, of_today) in [
        (here.noon(0), true),
        (here.noon(1), false),
        (here.noon(-1), false),
    ] {
        let found = looked_up(&here.ana, &vague, &shop(), (now, 7)).await;
        let found = found.expect("hers");
        assert_eq!(
            (found.coming, found.finished_of_today),
            (false, of_today),
            "{now}"
        );
    }

    // --- Fields she may not read ----------------------------------------------
    // Its own address: that it is empty is not hers to know either.
    here.install(&hiding("delivery", "address")).await;
    not_found(try_places(&here.ana, DELIVERY, &mapped(), &[&at_shop]).await);
    for (record, path) in [(&at_shop, shop()), (&at_home, home())] {
        assert_eq!(leads_to(&here.ana, record).await, None);
        assert_eq!(looked_up(&here.ana, record, &path, week).await, None);
    }
    // The recipient's, or who the recipient is.
    let homeless = || async {
        let found = places(&here.ana, &[&at_home, &at_shop]).await;
        let at: Vec<_> = found.iter().map(|place| place.at).collect();
        assert_eq!(at, [None, Some(SHOP)]);
        assert_eq!(found[0].address, None);
        assert_eq!(leads_to(&here.ana, &at_home).await, None);
        assert_eq!(looked_up(&here.ana, &at_home, &home(), week).await, None);
    };
    for (object, name) in [("recipient", "home_address"), ("delivery", "recipient")] {
        here.install(&hiding(object, name)).await;
        homeless().await;
    }
    // When it is, or how far along: it is not said to be to come.
    for name in ["due_at", "status"] {
        here.install(&hiding("delivery", name)).await;
        let found = looked_up(&here.ana, &at_shop, &shop(), week).await;
        let found = found.expect("hers");
        assert!(!found.coming && !found.finished_of_today, "{name}");
    }
    here.install(&deliveries()).await;
    assert_eq!(leads_to(&here.ana, &at_home).await, to_home);
    // A recipient not shared with her.
    here.make_recipients_private().await;
    homeless().await;

    // --- Deleted: nowhere -----------------------------------------------------
    here.delete(DELIVERY, &at_shop).await;
    assert!(places(&here.ana, &[&at_shop]).await.is_empty());
    assert_eq!(leads_to(&here.ana, &at_shop).await, None);
    assert_eq!(looked_up(&here.ana, &at_shop, &shop(), week).await, None);
}
