//! Whom a record's Call dials, on every backend (ADR 0041 §8): the first of
//! the numbers its plugin declares that the member can read, with the name
//! that goes with that number and no other.

use super::sample_plugin::*;
use platform_objects::record_calls::{declared_numbers, RecordCall};
use platform_objects::*;
use plugin_contract::CallNumberDecl;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const ROSA: &str = "+351914222333";
const CARER: &str = "+351961000999";
const CONTACT: &str = "+351912345678";

async fn dialled(
    member: &ObjectService,
    numbers: &[CallNumberDecl],
    delivery: &Record,
) -> Result<Option<(String, Option<String>)>, ObjectError> {
    let call = member
        .record_call(numbers, DELIVERY, &delivery.public_id)
        .await?;
    Ok(call.map(|RecordCall { number, name }| (number, name)))
}

async fn call(member: &ObjectService, delivery: &Record) -> Option<(String, Option<String>)> {
    let plugin = deliveries();
    let numbers = declared_numbers(&[&plugin], DELIVERY).expect("declared");
    dialled(member, numbers, delivery).await.expect("an answer")
}

fn who(number: &str, name: &str) -> Option<(String, Option<String>)> {
    Some((number.to_owned(), Some(name.to_owned())))
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let carer = json!({"name": "Clara", own("phone"): "+351 961 000 999"});
    let carer = here.recipient(carer).await;
    let rosa = here
        .recipient(json!({
            "name": "Rosa",
            own("phone"): "+351 914 222 333",
            own("carer"): carer.public_id,
        }))
        .await;
    let rui = json!({"name": "Rui", own("carer"): carer.public_id});
    let rui = here.recipient(rui).await;
    let nil = here.recipient(json!({"name": "Nil"})).await;
    let delivery = |recipient: &Record, phone: Value| {
        let ana = here.ana.clone();
        let values = json!({
            "name": "A delivery",
            own("due_at"): "2026-05-04T09:00:00Z",
            own("recipient"): recipient.public_id,
            own("contact_name"): "912 345 670",
            own("contact_phone"): phone,
        });
        async move { create(&ana, DELIVERY, values).await }
    };
    let typed = json!("+351 912 345 678");
    let to_rosa = delivery(&rosa, typed.clone()).await;
    let to_rui = delivery(&rui, typed.clone()).await;
    let to_nil = delivery(&nil, typed).await;
    let to_no_one = delivery(&nil, Value::Null).await;

    // --- The first there is, by its own name ----------------------------------
    assert_eq!(call(&here.ana, &to_rosa).await, who(ROSA, "Rosa"));
    assert_eq!(call(&here.ana, &to_rui).await, who(CARER, "Clara"));
    let to_contact = who(CONTACT, "912 345 670");
    assert_eq!(call(&here.ana, &to_nil).await, to_contact);
    assert_eq!(call(&here.ana, &to_no_one).await, None);
    let plugin = deliveries();
    assert!(declared_numbers(&[&plugin], RECIPIENT).is_none());
    assert!(declared_numbers(&[], DELIVERY).is_none());

    // --- No further than two references, and only a phone field ---------------
    let clara = json!({own("carer"): nil.public_id});
    here.change(RECIPIENT, &carer, clara).await;
    let phone = json!({own("phone"): "+351 933 000 111"});
    here.change(RECIPIENT, &nil, phone).await;
    let number = |phone: &str| {
        [CallNumberDecl {
            phone: phone.to_owned(),
            name: None,
        }]
    };
    for (path, found) in [
        ("recipient.carer.phone", Some((CARER.to_owned(), None))),
        ("recipient.carer.carer.phone", None),
        // Digits in a text are not a number to call.
        ("contact_name", None),
    ] {
        let dialled = dialled(&here.ana, &number(path), &to_rui).await;
        assert_eq!(dialled.expect("an answer"), found, "{path}");
    }

    // --- A record she cannot open says nothing --------------------------------
    // Public ids are counted in each workspace: the first delivery of the
    // other has the id of the first here, and is its own.
    let there = here.beside(other).await;
    let there_too = create(
        &there.ana,
        DELIVERY,
        json!({
            "name": "Theirs",
            own("due_at"): "2026-05-04T09:00:00Z",
            own("contact_phone"): "+351 912 345 678",
        }),
    )
    .await;
    assert_eq!(there_too.public_id, to_rosa.public_id);
    let to_contact_alone = Some((CONTACT.to_owned(), None));
    assert_eq!(call(&there.ana, &to_rosa).await, to_contact_alone);
    assert_eq!(call(&here.ana, &there_too).await, who(ROSA, "Rosa"));
    let numbers = declared_numbers(&[&plugin], DELIVERY).expect("declared");
    for (member, record) in [
        (&here.nobody, &to_rosa),
        (&here.ben, &to_rosa),
        (&there.ana, &to_rui),
    ] {
        assert!(matches!(
            dialled(member, numbers, record).await,
            Err(ObjectError::NotFound)
        ));
    }

    // Nor one of an object they may not read, though every member who may
    // sees all its records.
    assert!(matches!(
        here.nobody
            .record_call(&number("phone"), RECIPIENT, &rosa.public_id)
            .await,
        Err(ObjectError::NotFound)
    ));

    // --- What she may not read is passed over ---------------------------------
    // Deliveries alone: who the recipient is stays unsaid.
    let narrow = here.member_with(&[(DELIVERY, WRITES)]).await;
    let given = here.hand_to(&narrow, &to_rui).await;
    assert_eq!(call(&narrow, &given).await, to_contact);
    here.install(&hiding("recipient", "phone")).await;
    assert_eq!(call(&here.ana, &to_rosa).await, to_contact);
    here.install(&hiding("delivery", "recipient")).await;
    assert_eq!(call(&here.ana, &to_rosa).await, to_contact);
    // A name alone: the number is hers to call, and no name is given.
    here.install(&hiding("delivery", "contact_name")).await;
    here.make_recipients_private().await;
    assert_eq!(call(&here.ana, &to_rosa).await, to_contact_alone);
    // A recipient not shared with her is no one, whatever their fields.
    here.install(&deliveries()).await;
    assert_eq!(call(&here.ana, &to_rosa).await, to_contact);
    assert_eq!(call(&here.ana, &to_no_one).await, None);
    // The office reads them still.
    assert_eq!(call(&here.office, &to_rosa).await, who(ROSA, "Rosa"));
}
