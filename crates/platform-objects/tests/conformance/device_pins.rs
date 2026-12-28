//! Records kept on the device, on every backend (ADR 0041 §8): a pin is
//! checked when its plugin is installed, and answered as the member, so it
//! names their own records in its days, with the records those point at and
//! the ones pointing at them, and none they may not read.

use super::sample_plugin::*;
use super::{codes, context};
use chrono::{DateTime, Utc};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const FILTER: &str = "owner = $me AND example.deliveries:due_at >= YESTERDAY AND example.deliveries:due_at <= NEXT_N_DAYS:7";

async fn due(member: &ObjectService, at: DateTime<Utc>, recipient: &Record) -> Record {
    let values = json!({
        "name": "Delivery",
        own("recipient"): recipient.public_id,
        own("due_at"): at.to_rfc3339(),
    });
    create(member, DELIVERY, values).await
}

async fn parcel(member: &ObjectService, delivery: &Record) -> Record {
    let values = json!({"name": "Box", own("delivery"): delivery.public_id});
    create(member, PARCEL, values).await
}

/// What `member` keeps of `object`, in order of id.
async fn kept(member: &ObjectService, object: &str) -> Vec<String> {
    let mut pinned = member.pinned_records().await.expect("pinned");
    let mut ids = pinned.remove(object).unwrap_or_default();
    ids.sort();
    ids
}

fn ids(records: &[&Record]) -> Vec<String> {
    let mut ids: Vec<_> = records.iter().map(|r| r.public_id.clone()).collect();
    ids.sort();
    ids
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant).await;

    // --- What a pin may be is checked at install ------------------------------
    let refused = |manifest: Manifest| {
        let installer = here.installer();
        async move {
            let result = installer.install_plugin_objects(&manifest, context()).await;
            codes(&result.expect_err("refused"))
        }
    };
    for cap in ["cap = 0", "cap = 2001"] {
        assert_eq!(
            refused(edited("cap = 500", cap)).await,
            [device_pins::DEVICE_PIN_CAP_INVALID],
            "{cap}"
        );
    }
    let due_at = own("due_at");
    for (filter, code) in [
        // All a member will ever own, a bound alone, and bounds an OR widens.
        ("owner = $me".to_owned(), device_pins::DEVICE_PIN_UNBOUNDED),
        (
            format!("{due_at} >= YESTERDAY"),
            device_pins::DEVICE_PIN_UNBOUNDED,
        ),
        (
            format!("{due_at} >= YESTERDAY OR {due_at} <= TOMORROW"),
            device_pins::DEVICE_PIN_UNBOUNDED,
        ),
        // Another record's field.
        (
            format!("{}.name = 'x' AND {FILTER}", own("recipient")),
            device_pins::DEVICE_PIN_INVALID,
        ),
    ] {
        assert_eq!(refused(edited(FILTER, &filter)).await, [code], "{filter}");
    }

    // --- Ana's own of these days, with their recipient and parcels ------------
    let rosa = here.recipient(json!({"name": "Rosa"})).await;
    let rui = here.recipient(json!({"name": "Rui"})).await;
    let today = due(&here.ana, here.noon(0), &rosa).await;
    let soon = due(&here.ana, here.noon(3), &rosa).await;
    let later = due(&here.ana, here.noon(20), &rui).await;
    due(&here.ana, here.noon(-5), &rui).await;
    let bens = due(&here.ben, here.noon(1), &rosa).await;
    let box_today = parcel(&here.ana, &today).await;
    parcel(&here.ana, &later).await;
    // The office's own, on Ana's delivery: not shared with her.
    let hidden_box = create(
        &here.office,
        PARCEL,
        json!({"name": "Office's", own("delivery"): today.public_id}),
    )
    .await;
    assert_eq!(kept(&here.ana, DELIVERY).await, ids(&[&today, &soon]));
    assert_eq!(kept(&here.ana, RECIPIENT).await, ids(&[&rosa]));
    let parcels = kept(&here.ana, PARCEL).await;
    assert!(!parcels.contains(&hidden_box.public_id), "not hers to read");
    assert_eq!(parcels, ids(&[&box_today]));
    assert_eq!(kept(&here.ben, DELIVERY).await, ids(&[&bens]));

    // --- Another workspace's are its own --------------------------------------
    // Public ids are counted in each workspace, so it holds more before the
    // one that matters: an id of its own could not be told from one of ours.
    let there = here.beside(other).await;
    for name in ["Ivo", "Eva"] {
        there.recipient(json!({"name": name})).await;
    }
    let abroad = there.recipient(json!({"name": "Abroad"})).await;
    for _ in 0..5 {
        due(&there.ana, there.noon(20), &abroad).await;
    }
    let theirs = due(&there.ana, there.noon(0), &abroad).await;
    assert_eq!(kept(&here.ana, DELIVERY).await, ids(&[&today, &soon]));
    assert_eq!(kept(&here.ana, RECIPIENT).await, ids(&[&rosa]));
    assert_eq!(kept(&there.ana, DELIVERY).await, ids(&[&theirs]));
    assert_eq!(kept(&there.ana, RECIPIENT).await, ids(&[&abroad]));

    // --- What a member may not read -------------------------------------------
    // Their own of today, of an object they may not read.
    let nobodys = due(&here.office, here.noon(0), &rosa).await;
    here.hand_to(&here.nobody, &nobodys).await;
    assert!(here.nobody.pinned_records().await.expect("none").is_empty());
    // Deliveries alone: neither the recipient nor her own parcel comes with
    // hers, once her role may not read them.
    let access = [(DELIVERY, WRITES), (RECIPIENT, READS), (PARCEL, WRITES)];
    let narrow = here.member_with(&access).await;
    let given = here.hand_to(&narrow, &soon).await;
    let box_given = parcel(&narrow, &given).await;
    let all = |member: ObjectService| async move {
        serde_json::to_value(member.pinned_records().await.expect("pinned")).expect("json")
    };
    let (delivery, recipient) = (json!([given.public_id]), json!([rosa.public_id]));
    assert_eq!(
        all(narrow.clone()).await,
        json!({DELIVERY: delivery, RECIPIENT: recipient, PARCEL: [box_given.public_id]})
    );
    let role = narrow.caller().role_ids()[0];
    here.allow(PARCEL, role, AccessFlags::default()).await;
    assert_eq!(
        all(narrow.clone()).await,
        json!({DELIVERY: delivery, RECIPIENT: recipient})
    );
    here.allow(RECIPIENT, role, AccessFlags::default()).await;
    assert_eq!(all(narrow).await, json!({DELIVERY: delivery}));
    // Handed over, it is no longer Ana's to keep.
    assert_eq!(kept(&here.ana, DELIVERY).await, ids(&[&today]));
    // A lookup hidden from her: what it points at is not named.
    here.install(&hiding("delivery", "recipient")).await;
    assert_eq!(kept(&here.ana, DELIVERY).await, ids(&[&today]));
    assert!(kept(&here.ana, RECIPIENT).await.is_empty());
    // The day hidden from her: the pin says nothing.
    here.install(&hiding("delivery", "due_at")).await;
    assert!(here.ana.pinned_records().await.expect("none").is_empty());
    here.install(&deliveries()).await;
    assert_eq!(kept(&here.ana, RECIPIENT).await, ids(&[&rosa]));
    // A recipient not shared with her.
    here.make_recipients_private().await;
    assert_eq!(kept(&here.ana, DELIVERY).await, ids(&[&today]));
    assert!(kept(&here.ana, RECIPIENT).await.is_empty());

    here.suspend().await;
    assert!(here.ana.pinned_records().await.expect("none").is_empty());
}

/// The cap keeps the earliest records, and the earliest records' children.
pub async fn run_cap(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    here.install(&edited("cap = 500", "cap = 2")).await;
    let rosa = here.recipient(json!({"name": "Rosa"})).await;
    // The later ones are made first, so their ids come first: the cap must
    // not keep them for that.
    let last = due(&here.ana, here.noon(3), &rosa).await;
    let second = due(&here.ana, here.noon(2), &rosa).await;
    let first = due(&here.ana, here.noon(1), &rosa).await;
    let mut boxes = Vec::new();
    for delivery in [&last, &second, &second, &first, &first] {
        boxes.push(parcel(&here.ana, delivery).await);
    }
    assert_eq!(kept(&here.ana, DELIVERY).await, ids(&[&first, &second]));
    assert_eq!(
        kept(&here.ana, PARCEL).await,
        ids(&[&boxes[3], &boxes[4]]),
        "the first delivery keeps all of its own"
    );
    let shown: Value =
        serde_json::to_value(here.ana.pinned_records().await.expect("pinned")).expect("json");
    assert_eq!(shown[RECIPIENT], json!([rosa.public_id]));
}
