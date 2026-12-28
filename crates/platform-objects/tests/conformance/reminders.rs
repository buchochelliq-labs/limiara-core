//! Reminders on every backend (ADR 0054 §2, §5): what a device may remind
//! its member of is read as that member, and names only the times of their
//! own records still to come, in the next seven days, soonest first.

use super::sample_plugin::*;
use chrono::{DateTime, Duration, Utc};
use platform_objects::reminders::{
    ReminderAnswer, ReminderCandidate, ReminderOffer, MAX_REMINDER_RECORDS, WINDOW_DAYS,
};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

/// Whole seconds, so what is written is what is read back.
fn whole_now() -> DateTime<Utc> {
    DateTime::from_timestamp(Utc::now().timestamp(), 0).expect("now")
}

async fn due(member: &ObjectService, status: &str, at: DateTime<Utc>) -> Record {
    let values = json!({"name": status, own("status"): status, own("due_at"): at.to_rfc3339()});
    create(member, DELIVERY, values).await
}

async fn ahead(member: &ObjectService, now: DateTime<Utc>) -> ReminderAnswer {
    member
        .reminder_candidates(&[&deliveries()], now)
        .await
        .expect("reminder candidates")
}

/// How many minutes ahead of `now` each is, in the order given.
async fn minutes(member: &ObjectService, now: DateTime<Utc>) -> Vec<i64> {
    let candidates = ahead(member, now).await.candidates;
    let ahead = |candidate: &ReminderCandidate| (candidate.before - now).num_minutes();
    candidates.iter().map(ahead).collect()
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid, other: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let (now, minute) = (whole_now(), Duration::minutes(1));
    let reminder = own("next_delivery");

    // Offered before anything is ahead, and never to one who reads none.
    assert_eq!(
        ahead(&here.ana, now).await,
        ReminderAnswer {
            offers: vec![ReminderOffer {
                reminder: reminder.clone(),
                object: DELIVERY.into(),
            }],
            candidates: Vec::new(),
        }
    );
    assert_eq!(ahead(&here.nobody, now).await, ReminderAnswer::default());

    // --- Her own to come, whatever order they were made in --------------------
    let window = Duration::days(WINDOW_DAYS);
    let last = due(&here.ana, "planned", now + window).await;
    due(&here.ana, "planned", now + window + Duration::seconds(1)).await;
    due(&here.ana, "planned", now).await;
    let second = due(&here.ana, "planned", now + minute * 120).await;
    due(&here.ana, "on_the_way", now + minute * 20).await;
    for over in ["handing_over", "delivered", "called_off"] {
        due(&here.ana, over, now + minute * 30).await;
    }
    due(&here.ben, "planned", now + minute * 60).await;
    assert_eq!(
        minutes(&here.ana, now).await,
        [20, 120, window.num_minutes()]
    );
    assert_eq!(
        ahead(&here.ana, now).await.candidates[0],
        ReminderCandidate {
            reminder,
            object: DELIVERY.into(),
            before: now + minute * 20,
        }
    );
    assert_eq!(minutes(&here.ben, now).await, [60]);
    // The office reads them all, and none is its own.
    assert!(minutes(&here.office, now).await.is_empty());
    here.delete(DELIVERY, &last).await;

    // --- Another workspace's are its own --------------------------------------
    let there = here.beside(other).await;
    due(&there.ana, "planned", now + minute * 5).await;
    assert_eq!(minutes(&here.ana, now).await, [20, 120]);
    assert_eq!(minutes(&there.ana, now).await, [5]);

    // --- A field she may not read: no time, and no offer ----------------------
    for name in ["due_at", "status"] {
        here.install(&hiding("delivery", name)).await;
        assert_eq!(
            ahead(&here.ana, now).await,
            ReminderAnswer::default(),
            "{name}"
        );
    }
    here.install(&deliveries()).await;

    // --- Handed to Ben: it leaves hers and joins his, in order ----------------
    here.hand_to(&here.ben, &second).await;
    assert_eq!(minutes(&here.ana, now).await, [20]);
    assert_eq!(minutes(&here.ben, now).await, [60, 120]);

    here.suspend().await;
    assert_eq!(ahead(&here.ben, now).await, ReminderAnswer::default());
}

/// More than one answer holds: the soonest are kept.
pub async fn run_cap(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let here = Workspace::new(&store, tenant).await;
    let now = whole_now();
    let most = i64::from(MAX_REMINDER_RECORDS);
    for minute in (1..=most + 1).rev() {
        due(&here.ana, "planned", now + Duration::minutes(minute)).await;
    }
    assert_eq!(
        minutes(&here.ana, now).await,
        (1..=most).collect::<Vec<_>>()
    );
}
