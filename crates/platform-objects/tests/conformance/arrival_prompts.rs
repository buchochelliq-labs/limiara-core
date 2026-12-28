//! Arrival prompts on every backend (ADR 0041 §13): what a device may ask
//! its member about on arriving is read as that member, names only their
//! own records of today that the prompt's action would run on, and only at
//! an address they may read.

use super::context;
use super::sample_plugin::*;
use chrono::{DateTime, Duration, NaiveTime, Utc};
use platform_objects::arrival_prompts::{ArrivalAnswer, ArrivalCandidate, MAX_ARRIVAL_RECORDS};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const HOME: (f64, f64) = (38.7223, -9.1393);
const SHOP: (f64, f64) = (38.7101, -9.1427);

/// A time of today, `minute` after it began, whatever the time is now.
fn today(minute: i64) -> DateTime<Utc> {
    Utc::now().date_naive().and_time(NaiveTime::MIN).and_utc() + Duration::minutes(minute)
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
        own("due_until"): (at + Duration::hours(1)).to_rfc3339(),
        own("address"): address,
    });
    create(member, DELIVERY, values).await
}

async fn asked(member: &ObjectService) -> ArrivalAnswer {
    member
        .arrival_candidates(&[&deliveries()])
        .await
        .expect("arrival candidates")
}

/// Those a device is asked to watch for, by name.
async fn placed(member: &ObjectService) -> Vec<String> {
    let candidates = asked(member).await.candidates;
    candidates.into_iter().map(|due| due.name).collect()
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let prompt = own("hand_over");
    let nothing_due = ArrivalAnswer {
        prompts: vec![prompt.clone()],
        ..ArrivalAnswer::default()
    };
    assert_eq!(asked(&here.ana).await, nothing_due);
    assert_eq!(asked(&here.nobody).await, ArrivalAnswer::default());

    // --- Her own of today, where each is --------------------------------------
    let rosa = json!({"name": "Rosa", own("home_address"): address("Rua do Lar 1", Some(HOME))});
    let rosa = here.recipient(rosa).await;
    let vague = address("Rua sem ponto", None);
    let rui = json!({"name": "Rui", own("home_address"): vague.clone()});
    let rui = here.recipient(rui).await;
    let nil = here.recipient(json!({"name": "Nil"})).await;
    let at_home = due(&here.ana, "At home", today(20), &rosa, Value::Null).await;
    let shop = address("Rua da Loja 2", Some(SHOP));
    let at_shop = due(&here.ana, "At a shop", today(10), &rosa, shop.clone()).await;
    // An address without coordinates is told apart, and the recipient's,
    // which is another place, does not stand in for it.
    due(&here.ana, "Vague", today(30), &rosa, vague).await;
    due(&here.ana, "Vague home", today(40), &rui, Value::Null).await;
    due(&here.ana, "Nowhere", today(45), &nil, Value::Null).await;
    let tomorrow = today(0) + Duration::days(1);
    due(&here.ana, "Tomorrow", tomorrow, &rosa, shop.clone()).await;
    due(&here.ben, "Ben's", today(15), &rosa, shop.clone()).await;
    let answer = asked(&here.ana).await;
    assert_eq!(answer.prompts, [prompt.as_str()]);
    let candidate = |record: &Record, minute, (latitude, longitude)| ArrivalCandidate {
        prompt: prompt.clone(),
        object: DELIVERY.into(),
        record: record.public_id.clone(),
        name: record.name.clone(),
        version: record.version,
        action: "arrive".into(),
        starts: today(minute),
        ends: Some(today(minute + 60)),
        latitude,
        longitude,
    };
    assert_eq!(
        answer.candidates,
        [candidate(&at_shop, 10, SHOP), candidate(&at_home, 20, HOME)]
    );
    let home = format!("{}>{}", own("recipient"), own("home_address"));
    let unplaced: Vec<_> = answer
        .unplaced
        .iter()
        .map(|due| (due.name.as_str(), due.address.key()))
        .collect();
    assert_eq!(unplaced, [("Vague", own("address")), ("Vague home", home)]);
    assert_eq!(placed(&here.ben).await, ["Ben's"]);
    assert_eq!(asked(&here.office).await, nothing_due);

    // --- Another workspace's are its own --------------------------------------
    let there = here.beside(other).await;
    let abroad = there.recipient(json!({"name": "Abroad"})).await;
    due(&there.ana, "Theirs", today(5), &abroad, shop.clone()).await;
    assert_eq!(placed(&here.ana).await, ["At a shop", "At home"]);
    assert_eq!(placed(&there.ana).await, ["Theirs"]);

    // --- Only while its action would run for her ------------------------------
    let run = RunQuickAction {
        expected_version: at_shop.version,
        values: Default::default(),
    };
    here.ana
        .run_quick_action(DELIVERY, &at_shop.public_id, "arrive", run, context())
        .await
        .expect("arrived");
    assert_eq!(placed(&here.ana).await, ["At home"]);
    // One who may read their own deliveries and not change them.
    let reader = here
        .member_with(&[(DELIVERY, READS), (RECIPIENT, READS)])
        .await;
    let read_only = due(&here.office, "Read only", today(50), &rosa, shop).await;
    let read_only = here.hand_to(&reader, &read_only).await;
    assert_eq!(asked(&reader).await, nothing_due);
    here.hand_to(&here.ana, &read_only).await;
    assert_eq!(placed(&here.ana).await, ["At home", "Read only"]);

    // --- An address she may not read is nowhere, and neither is the next ------
    for (object, name, left) in [
        ("recipient", "home_address", vec!["Read only"]),
        ("delivery", "address", vec![]),
        ("delivery", "recipient", vec!["Read only"]),
    ] {
        here.install(&hiding(object, name)).await;
        let answer = asked(&here.ana).await;
        let names: Vec<_> = answer.candidates.iter().map(|due| &due.name).collect();
        assert_eq!(names, left, "{name}");
        assert!(
            answer.unplaced.iter().all(|due| due.name != "At home"),
            "{name}"
        );
    }
    // Nor is one whose time she may not read asked about, nor offered.
    here.install(&hiding("delivery", "due_at")).await;
    assert_eq!(asked(&here.ana).await, ArrivalAnswer::default());
    here.install(&deliveries()).await;
    assert_eq!(placed(&here.ana).await, ["At home", "Read only"]);
    // A recipient not shared with her: their home is not told.
    here.make_recipients_private().await;
    let answer = asked(&here.ana).await;
    assert_eq!(answer.candidates.len(), 1);
    assert_eq!(answer.candidates[0].name, "Read only");
    assert!(answer.unplaced.iter().all(|due| due.name != "At home"));

    here.suspend().await;
    assert_eq!(asked(&here.ana).await, ArrivalAnswer::default());
}

/// More than one answer holds: the first of the day are kept.
pub async fn run_cap(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let rosa = here.recipient(json!({"name": "Rosa"})).await;
    let most = i64::from(MAX_ARRIVAL_RECORDS);
    for minute in (0..=most).rev() {
        let shop = address("Rua da Loja 2", Some(SHOP));
        due(&here.ana, &minute.to_string(), today(minute), &rosa, shop).await;
    }
    let first: Vec<_> = (0..most).map(|minute| minute.to_string()).collect();
    assert_eq!(placed(&here.ana).await, first);
}
