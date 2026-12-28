//! Activities in progress on every backend (ADR 0054 §2, §4): what a device
//! may show its member as in progress is read as that member, and names
//! only their own records: those in progress, the earliest first, then
//! those in the state before, the last to enter it first.

use super::sample_plugin::*;
use chrono::{DateTime, Duration, Utc};
use platform_objects::progress_activities::{
    EarlierOffer, ProgressAnswer, ProgressCandidate, ProgressOffer, MAX_PROGRESS_RECORDS,
};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

/// A delivery being handed over since `since`.
async fn arrived(member: &ObjectService, since: DateTime<Utc>) -> Record {
    let values = json!({
        "name": "Handing over",
        own("due_at"): since.to_rfc3339(),
        own("status"): "handing_over",
        own("arrived_at"): since.to_rfc3339(),
    });
    create(member, DELIVERY, values).await
}

/// A delivery its member set off to at `since`.
async fn left(member: &ObjectService, since: DateTime<Utc>) -> Record {
    let values = json!({
        "name": "On the way",
        own("due_at"): since.to_rfc3339(),
        own("status"): "on_the_way",
        own("left_at"): since.to_rfc3339(),
    });
    create(member, DELIVERY, values).await
}

async fn shown(member: &ObjectService) -> ProgressAnswer {
    member
        .progress_candidates(&[&deliveries()])
        .await
        .expect("progress candidates")
}

async fn records(member: &ObjectService) -> Vec<String> {
    let candidates = shown(member).await.candidates;
    candidates.into_iter().map(|shown| shown.record).collect()
}

fn ids(records: &[&Record]) -> Vec<String> {
    records.iter().map(|r| r.public_id.clone()).collect()
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let now = whole_now();
    let ago = |minutes| now - Duration::minutes(minutes);
    let activity = own("delivery_in_progress");
    let offer = ProgressOffer {
        activity: activity.clone(),
        object: DELIVERY.into(),
        when_field: own("status"),
        when_values: vec!["handing_over".into()],
        since_field: own("arrived_at"),
        earlier: Some(EarlierOffer {
            when_values: vec!["on_the_way".into()],
            since_field: own("left_at"),
        }),
    };
    let nothing_yet = ProgressAnswer {
        offers: vec![offer],
        candidates: Vec::new(),
    };
    assert_eq!(shown(&here.ana).await, nothing_yet);
    assert_eq!(shown(&here.nobody).await, ProgressAnswer::default());

    // --- Her own, in progress before on the way -------------------------------
    let since = ago(60);
    let second = arrived(&here.ana, since).await;
    let first = arrived(&here.ana, ago(120)).await;
    let forgotten = left(&here.ana, ago(600)).await;
    let leaving = left(&here.ana, ago(5)).await;
    let bens = arrived(&here.ben, ago(180)).await;
    let planned = json!({"name": "Planned", own("due_at"): since.to_rfc3339()});
    create(&here.ana, DELIVERY, planned).await;
    // Without the time it began there is nothing to count from.
    let timeless = json!({
        "name": "Timeless",
        own("due_at"): since.to_rfc3339(),
        own("status"): "handing_over",
    });
    create(&here.ana, DELIVERY, timeless).await;
    let answer = shown(&here.ana).await;
    assert_eq!(answer.offers, nothing_yet.offers);
    assert_eq!(
        records(&here.ana).await,
        ids(&[&first, &second, &leaving, &forgotten])
    );
    let earlier: Vec<_> = answer.candidates.iter().map(|c| c.earlier).collect();
    assert_eq!(earlier, [false, false, true, true]);
    assert_eq!(
        answer.candidates[1],
        ProgressCandidate {
            activity,
            object: DELIVERY.into(),
            record: second.public_id.clone(),
            earlier: false,
            since,
        }
    );
    assert_eq!(records(&here.ben).await, ids(&[&bens]));
    assert_eq!(shown(&here.office).await, nothing_yet);

    // --- Another workspace's are its own --------------------------------------
    let there = here.beside(other).await;
    let theirs = arrived(&there.ana, ago(240)).await;
    assert_eq!(
        records(&here.ana).await,
        ids(&[&first, &second, &leaving, &forgotten])
    );
    assert_eq!(records(&there.ana).await, ids(&[&theirs]));

    // --- Made: no longer in progress ------------------------------------------
    here.change(DELIVERY, &first, json!({own("status"): "delivered"}))
        .await;
    here.delete(DELIVERY, &forgotten).await;
    assert_eq!(records(&here.ana).await, ids(&[&second, &leaving]));

    // --- Fields she may not read ----------------------------------------------
    // When she left: that state alone is left out.
    here.install(&hiding("delivery", "left_at")).await;
    let answer = shown(&here.ana).await;
    assert_eq!(answer.offers[0].earlier, None);
    assert_eq!(records(&here.ana).await, ids(&[&second]));
    // When it began, or how far along it is: nothing at all.
    for name in ["arrived_at", "status"] {
        here.install(&hiding("delivery", name)).await;
        assert_eq!(shown(&here.ana).await, ProgressAnswer::default(), "{name}");
    }
    here.install(&deliveries()).await;

    // --- Handed to Ben: it leaves hers and joins his --------------------------
    here.hand_to(&here.ben, &second).await;
    assert_eq!(records(&here.ana).await, ids(&[&leaving]));
    assert_eq!(records(&here.ben).await, ids(&[&bens, &second]));

    here.suspend().await;
    assert_eq!(shown(&here.ben).await, ProgressAnswer::default());
}

/// Each state is read on its own, up to its limit: many on the way hide
/// nothing in progress, and the last set off to are the ones kept.
pub async fn run_cap(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let now = whole_now();
    let ago = |minutes| now - Duration::minutes(minutes);
    let working = arrived(&here.ana, ago(1)).await;
    let most = usize::from(MAX_PROGRESS_RECORDS);
    // The first set off to is made first: its id must not keep it.
    let mut leaving = Vec::new();
    for minutes in (0..=i64::from(MAX_PROGRESS_RECORDS)).rev() {
        leaving.push(left(&here.ana, ago(10 + minutes)).await);
    }
    leaving.reverse();
    let kept = std::iter::once(&working).chain(&leaving[..most]);
    assert_eq!(records(&here.ana).await, ids(&kept.collect::<Vec<_>>()));
    for _ in 0..most {
        arrived(&here.ana, ago(2)).await;
    }
    let candidates = shown(&here.ana).await.candidates;
    let in_progress = candidates.iter().filter(|shown| !shown.earlier).count();
    assert_eq!((in_progress, candidates.len()), (most, most * 2));
}
