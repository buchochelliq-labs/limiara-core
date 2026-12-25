//! Deleting for good and emptying while others change the same records (ADR
//! 0056 §5): what a member saved meanwhile stands, and nothing goes that
//! the question did not count.

use super::bin_removal::{
    add, admin, assert_conflict, binned, delete, delete_one, deletion, first, jobs, person, place,
    tickets, undelete, visit, Place, CREW, JOB, NOTE, PLUGIN, TICKET, VISIT,
};
use super::{context, field, object};
use chrono::{DateTime, TimeDelta, Utc};
use platform_objects::*;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// Changes a record in a transaction of the store's own, past the engine.
async fn edit(tx: &mut dyn ObjectTx, id: Uuid, change: impl FnOnce(&mut Record)) -> Record {
    let mut record = tx.record_by_id(id).await.expect("read").expect("record");
    let version = record.version;
    change(&mut record);
    assert!(tx.update_record(&record, version).await.expect("edit"));
    record
}

/// [`edit`], committed by itself.
async fn set(
    store: &Arc<dyn ObjectStore>,
    tenant: Uuid,
    id: Uuid,
    change: impl FnOnce(&mut Record),
) -> Record {
    let mut tx = store.begin(tenant).await.expect("tx");
    let record = edit(tx.as_mut(), id, change).await;
    tx.commit().await.expect("commit");
    record
}

/// Puts a record in the bin at a moment before the cut-off, as a deletion
/// does that began before the question and commits after it.
fn deleted_at(moment: DateTime<Utc>) -> impl FnOnce(&mut Record) {
    move |record| record.deleted_at = Some(moment)
}

fn live(record: &mut Record) {
    record.deleted_at = None;
    record.deleted_by = None;
}

/// What `change` starts, once it waits for a transaction the test holds.
async fn waiting<T: Send + 'static>(
    change: impl std::future::Future<Output = T> + Send + 'static,
) -> JoinHandle<T> {
    let running = tokio::spawn(change);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!running.is_finished(), "it waits");
    running
}

fn emptying(admin: &ObjectService, batch: &BinBatch) -> impl std::future::Future<Output = Emptied> {
    let (admin, batch) = (admin.clone(), batch.clone());
    async move { admin.empty_bin(&batch, person()).await }
}

type Emptied = Result<BinEmptied, ObjectError>;

async fn notes(admin: &ObjectService) {
    admin
        .create_object(object("note", "Note"), context())
        .await
        .expect("note");
}

/// Lets a note be about a job.
async fn notes_about_jobs(admin: &ObjectService) {
    notes(admin).await;
    let mut lookup = field("about", FieldType::Lookup);
    lookup.reference_object = Some(JOB.into());
    admin
        .create_field(NOTE, lookup, context())
        .await
        .expect("lookup");
}

/// Something that may be about a job, in use while that job is in the bin.
async fn about(admin: &ObjectService, name: &str) -> (Record, Record) {
    let job = add(admin, JOB, json!({"name": "Shed"})).await;
    let memo = add(
        admin,
        NOTE,
        json!({"name": name, "custom:about": job.public_id}),
    )
    .await;
    delete(admin, NOTE, &memo.public_id).await;
    let job = delete(admin, JOB, &job.public_id).await;
    (undelete(admin, NOTE, &memo.public_id).await, job)
}

/// A member points a record elsewhere while what it pointed to is being
/// removed: their save stands, whether the member's emptying or the 15-day
/// purge is under way. Needs a store where two changes run at once.
pub async fn links(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    jobs(&admin).await;
    notes_about_jobs(&admin).await;
    let tap = add(&admin, JOB, json!({"name": "Tap"})).await;
    let purge = |store: &Arc<dyn ObjectStore>| {
        let later = Utc::now() + TimeDelta::days(16);
        purge_recycle_bin(store.clone(), tenant, later, Duration::from_secs(60))
    };

    for purging in [false, true] {
        // The purge takes the latest deletion first, emptying the earliest:
        // each comes to the held record after the job.
        let earlier = binned(&admin, NOTE, "Earlier").await;
        let (memo, shed) = about(&admin, "Paint").await;
        let later = binned(&admin, NOTE, "Later").await;
        let asked = admin.ask_to_empty_bin().await.expect("question");
        let mut held = store.begin(tenant).await.expect("tx");
        let last = if purging { &earlier } else { &later };
        assert!(held.claim_purge(last.id, None).await.expect("held"));
        let store_ = store.clone();
        let (engine, batch) = (admin.clone(), first(&asked));
        let purge = purge(&store_);
        let removing = waiting(async move {
            if purging {
                purge.await.map(|done| done.purged)
            } else {
                let done = engine.empty_bin(&batch, person()).await;
                done.map(|done| done.deleted)
            }
        })
        .await;
        let mut values = Map::new();
        values.insert("custom:about".into(), json!(tap.public_id));
        let saved = admin
            .update_record(NOTE, &memo.public_id, memo.version, &values, context())
            .await
            .expect("the member's save does not wait");
        assert!(!removing.is_finished());
        held.commit().await.expect("release");
        assert_eq!(removing.await.expect("ran").expect("removed"), 3);
        assert_eq!(place(&store, tenant, &shed).await, Place::Gone);
        let now = admin
            .get_record(NOTE, &memo.public_id, false)
            .await
            .expect("memo");
        assert_eq!(
            (now.version, now.values.get("custom:about")),
            (saved.version, Some(&json!(tap.public_id))),
            "purging: {purging}"
        );
    }

    // A save under way when the link is cleared is waited for, and kept.
    let (memo, shed) = about(&admin, "Door").await;
    let mut save = store.begin(tenant).await.expect("tx");
    edit(save.as_mut(), memo.id, |memo| {
        memo.notes = Some("Blue".into());
        memo.version += 1;
    })
    .await;
    let removing = waiting(purge(&store)).await;
    save.commit().await.expect("save");
    assert_eq!(removing.await.expect("ran").expect("purged").purged, 1);
    assert_eq!(place(&store, tenant, &shed).await, Place::Gone);
    let now = admin
        .get_record(NOTE, &memo.public_id, false)
        .await
        .expect("memo");
    assert_eq!(now.notes.as_deref(), Some("Blue"));
    assert!(!now.values.contains_key("custom:about"));
}

/// A detail the answer says stays is not taken by its master in the same
/// request, whichever comes first.
pub async fn chosen_details(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    jobs(&admin).await;
    let north = add(&admin, CREW, json!({"name": "North"})).await;
    let roof = add(&admin, JOB, json!({"name": "Roof"})).await;
    let apart = visit(&admin, "Apart", &roof, &north).await;
    let along = visit(&admin, "Along", &roof, &north).await;
    let seen = delete(&admin, VISIT, &apart.public_id).await;
    undelete(&admin, VISIT, &apart.public_id).await;
    let apart = delete(&admin, VISIT, &apart.public_id).await;
    let roof = delete(&admin, JOB, &roof.public_id).await;

    let stale = (VISIT, &seen, BinStays::VersionConflict);
    let misnamed = (NOTE, &apart, BinStays::NotFound);
    for (of, detail, why) in [stale, misnamed] {
        for master_first in [false, true] {
            let mut chosen = vec![deletion(of, detail, 0), deletion(JOB, &roof, 2)];
            let mut answer = vec![Err(why), Err(BinStays::LinkedChanged)];
            if master_first {
                chosen.reverse();
                answer.reverse();
            }
            let records: Vec<BinChoice> =
                chosen.iter().map(|chosen| chosen.record.clone()).collect();
            let question = admin.ask_to_delete_from_bin(&records).await;
            let question = question.expect("question");
            assert_eq!((question.records, question.linked), (answer.clone(), 0));
            let done = admin
                .delete_from_bin(&chosen, person())
                .await
                .expect("done");
            assert_eq!((done.records, done.deleted), (answer, 0));
            for record in [&roof, &apart, &along] {
                assert_eq!(place(&store, tenant, record).await, Place::Bin);
            }
        }
    }
    // As shown, both go, in either order.
    let chosen = [deletion(JOB, &roof, 2), deletion(VISIT, &apart, 0)];
    let done = admin
        .delete_from_bin(&chosen, person())
        .await
        .expect("done");
    assert_eq!((done.records, done.deleted), (vec![Ok(2), Ok(0)], 3));
}

/// As many records as the member was told of are not enough: they have to
/// be the same ones, before the first batch, before a later one, and while
/// one runs.
pub async fn others(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    jobs(&admin).await;
    notes_about_jobs(&admin).await;
    let changed = "recycle_bin.changed";
    // The first to go, and the last, whose link to it is cleared then: the
    // engine's own edit is no change of the bin.
    let (memo, shed) = about(&admin, "Paint").await;
    let mut bin = Vec::new();
    for number in 0..103 {
        bin.push(binned(&admin, NOTE, &format!("Counted {number}")).await);
    }
    set(&store, tenant, memo.id, deleted_at(Utc::now())).await;
    let late = add(&admin, NOTE, json!({"name": "Late"})).await;
    let early = bin[0].deleted_at.expect("deleted");

    // The number has to be the one the member was told, too.
    let batch = first(&admin.ask_to_empty_bin().await.expect("question"));
    for count in [batch.count - 1, batch.count + 1] {
        let other = BinBatch {
            count,
            ..batch.clone()
        };
        assert_conflict(admin.empty_bin(&other, person()).await, changed);
    }
    // One left the bin, and another came to it from before the cut-off.
    let before = set(&store, tenant, bin[102].id, live).await;
    set(&store, tenant, late.id, deleted_at(early)).await;
    assert_conflict(admin.empty_bin(&batch, person()).await, changed);
    assert_eq!(place(&store, tenant, &bin[0]).await, Place::Bin);
    // The same record at another version is another deletion.
    set(&store, tenant, late.id, live).await;
    set(&store, tenant, before.id, |record| {
        record.deleted_at = bin[102].deleted_at;
        record.version += 2;
    })
    .await;
    assert_conflict(admin.empty_bin(&batch, person()).await, changed);
    set(&store, tenant, before.id, |record| record.version -= 2).await;

    // The same while a batch runs: it waits at the first record, one that
    // was counted is restored, and one that was not takes its place.
    let mut meanwhile = store.begin(tenant).await.expect("tx");
    assert!(meanwhile.claim_purge(bin[0].id, None).await.expect("held"));
    edit(meanwhile.as_mut(), bin[102].id, live).await;
    edit(meanwhile.as_mut(), late.id, deleted_at(early)).await;
    let running = waiting(emptying(&admin, &batch)).await;
    meanwhile.commit().await.expect("commit");
    assert_conflict(running.await.expect("ran"), changed);
    assert_eq!(place(&store, tenant, &bin[0]).await, Place::Bin);
    set(&store, tenant, late.id, live).await;
    set(&store, tenant, bin[102].id, |record| {
        record.deleted_at = bin[102].deleted_at;
    })
    .await;

    // The first batch is as it was asked; before the next the bin changes.
    let done = admin.empty_bin(&batch, person()).await.expect("first");
    assert_eq!((done.deleted, done.remaining), (100, 5));
    assert_eq!(place(&store, tenant, &shed).await, Place::Gone);
    let next = BinBatch {
        count: done.remaining,
        cursor: done.next_cursor,
        ..batch
    };
    set(&store, tenant, bin[102].id, live).await;
    let after = bin[101].deleted_at.expect("deleted");
    set(&store, tenant, late.id, deleted_at(after)).await;
    assert_conflict(admin.empty_bin(&next, person()).await, changed);
    assert_eq!(place(&store, tenant, &bin[101]).await, Place::Bin);
    assert_eq!(place(&store, tenant, &late).await, Place::Bin);

    // A detail that comes to the bin while its master is about to go was
    // not counted, so neither goes.
    let north = add(&admin, CREW, json!({"name": "North"})).await;
    let roof = add(&admin, JOB, json!({"name": "Roof"})).await;
    let detail = visit(&admin, "Late", &roof, &north).await;
    let roof = delete(&admin, JOB, &roof.public_id).await;
    set(&store, tenant, detail.id, live).await;
    let batch = first(&admin.ask_to_empty_bin().await.expect("question"));
    let mut meanwhile = store.begin(tenant).await.expect("tx");
    assert!(meanwhile
        .claim_purge(bin[101].id, None)
        .await
        .expect("held"));
    let moment = roof.deleted_at.expect("deleted");
    edit(meanwhile.as_mut(), detail.id, deleted_at(moment)).await;
    let running = waiting(emptying(&admin, &batch)).await;
    meanwhile.commit().await.expect("commit");
    assert_conflict(running.await.expect("ran"), changed);
    for record in [&roof, &detail, &bin[101]] {
        assert_eq!(place(&store, tenant, record).await, Place::Bin);
    }
}

/// A detail in use, or deleted after the cut-off, keeps its master in the
/// bin, and does not stop the rest.
pub async fn details_that_stay(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    jobs(&admin).await;
    notes(&admin).await;
    let north = add(&admin, CREW, json!({"name": "North"})).await;
    let mut kept = Vec::new();
    for name in ["In use", "Late"] {
        let job = add(&admin, JOB, json!({"name": name})).await;
        let detail = visit(&admin, name, &job, &north).await;
        let job = delete(&admin, JOB, &job.public_id).await;
        kept.push((job, detail));
    }
    let free = binned(&admin, NOTE, "Free").await;
    let [(used_job, used), (late_job, late)] = &kept[..] else {
        panic!("two jobs");
    };
    set(&store, tenant, used.id, live).await;
    set(&store, tenant, late.id, live).await;

    // Chosen by itself, with every linked record it could have.
    assert_eq!(
        delete_one(&admin, JOB, used_job, 5).await,
        Err(BinStays::LinkedChanged)
    );
    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!(asked.counts.going, 3);
    let after = asked.cutoff + TimeDelta::milliseconds(1);
    set(&store, tenant, late.id, deleted_at(after)).await;
    let done = admin.empty_bin(&first(&asked), person()).await;
    let done = done.expect("the rest goes");
    // They were counted as going, so the answer says that they are left,
    // though no batch follows.
    assert_eq!((done.deleted, done.remaining), (1, 2));
    assert_eq!(done.next_cursor, None);
    assert_eq!(place(&store, tenant, &free).await, Place::Gone);
    for record in [used_job, late_job, late] {
        assert_eq!(place(&store, tenant, record).await, Place::Bin);
    }
    assert_eq!(place(&store, tenant, used).await, Place::Live);
}

/// Restored and deleted again while the deletion for good waits for it: it
/// is not the deletion the member saw.
pub async fn deleted_again(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    notes(&admin).await;
    let seen = binned(&admin, NOTE, "Twice").await;
    let mut meanwhile = store.begin(tenant).await.expect("tx");
    edit(meanwhile.as_mut(), seen.id, |record| {
        live(record);
        record.version += 1;
    })
    .await;
    edit(meanwhile.as_mut(), seen.id, |record| {
        record.deleted_at = Some(Utc::now());
        record.version += 1;
    })
    .await;
    let engine = admin.clone();
    let chosen = [deletion(NOTE, &seen, 0)];
    let running = waiting(async move { engine.delete_from_bin(&chosen, person()).await }).await;
    meanwhile.commit().await.expect("commit");
    let done = running.await.expect("ran").expect("answer");
    assert_eq!(done.records, [Err(BinStays::VersionConflict)]);
    assert_eq!(place(&store, tenant, &seen).await, Place::Bin);
}

/// A plugin turned on between two records of one request, and one turned
/// off while a batch runs: what the answer said stays does, and what the
/// batch has not come to. Needs a store where two changes run at once.
pub async fn turned_off(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    let installer = tickets(&store, tenant, &admin).await;
    notes(&admin).await;
    admin
        .create_object(object("visit", "Visit"), context())
        .await
        .expect("visit");
    let mut master = field("job", FieldType::MasterDetail);
    master.reference_object = Some(JOB.into());
    admin
        .create_field(VISIT, master, context())
        .await
        .expect("master");
    // The ticket is out of reach at first, and says so; its job comes to
    // be free while the request waits at the note.
    let slates = add(&admin, JOB, json!({"name": "Slates"})).await;
    let values = json!({"name": "Order", "custom:job": slates.public_id});
    let order = add(&admin, TICKET, values).await;
    let slates = delete(&admin, JOB, &slates.public_id).await;
    let order = admin
        .get_record(TICKET, &order.public_id, true)
        .await
        .expect("in the bin");
    let note = binned(&admin, NOTE, "Between").await;
    let off = installer.suspend_plugin_objects(PLUGIN, context()).await;
    off.expect("off");
    let mut hold = store.begin(tenant).await.expect("tx");
    assert!(hold.claim_purge(note.id, None).await.expect("held"));
    let engine = admin.clone();
    let chosen = [
        deletion(TICKET, &order, 0),
        deletion(NOTE, &note, 0),
        deletion(JOB, &slates, 1),
    ];
    let running = waiting(async move { engine.delete_from_bin(&chosen, person()).await }).await;
    let on = installer.resume_plugin_objects(PLUGIN, context()).await;
    on.expect("on");
    hold.commit().await.expect("release");
    let done = running.await.expect("ran").expect("answer");
    assert_eq!(
        done.records,
        [Err(BinStays::NotFound), Ok(0), Err(BinStays::LinkedChanged)]
    );
    assert_eq!(place(&store, tenant, &order).await, Place::Bin);
    assert_eq!(delete_one(&admin, JOB, &slates, 1).await, Ok(1));

    // One read of the bin and more: a note, then visits that wait for
    // their job, which comes last.
    let held = binned(&admin, NOTE, "Held").await;
    let roof = add(&admin, JOB, json!({"name": "Roof"})).await;
    for number in 0..500 {
        let values: Value = json!({"name": format!("{number}"), "custom:job": roof.public_id});
        add(&admin, VISIT, values).await;
    }
    let roof = delete(&admin, JOB, &roof.public_id).await;
    let tied = add(&admin, JOB, json!({"name": "Tied"})).await;
    let values = json!({"name": "Slates", "custom:job": tied.public_id});
    let ticket = add(&admin, TICKET, values).await;
    let tied = delete(&admin, JOB, &tied.public_id).await;
    let last = set(&store, tenant, roof.id, deleted_at(Utc::now())).await;
    assert!(last.deleted_at > tied.deleted_at);

    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!((asked.counts.going, asked.counts.staying), (504, 0));
    let mut hold = store.begin(tenant).await.expect("tx");
    assert!(hold.claim_purge(held.id, None).await.expect("held"));
    let running = waiting(emptying(&admin, &first(&asked))).await;
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");
    hold.commit().await.expect("release");
    let done = running.await.expect("ran").expect("emptied");
    assert_eq!(
        (done.deleted, done.feature_off, done.remaining),
        (502, 2, 0)
    );
    assert_eq!(place(&store, tenant, &roof).await, Place::Gone);
    for record in [&tied, &ticket] {
        assert_eq!(place(&store, tenant, record).await, Place::Bin);
    }
}
