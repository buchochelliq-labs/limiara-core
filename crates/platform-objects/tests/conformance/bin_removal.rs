//! Deleting for good from the one recycle bin, and emptying it (ADR 0056
//! §5): who may, that only what the member was shown goes, and that the
//! answer says exactly what went and what stayed.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use platform_objects::source::Assistant;
use platform_objects::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub(super) const PLUGIN: &str = "example.tracker";
pub(super) const TICKET: &str = "example.tracker:ticket";
pub(super) const NOTE: &str = "custom:note";
pub(super) const JOB: &str = "custom:job";
pub(super) const CREW: &str = "custom:crew";
pub(super) const VISIT: &str = "custom:visit";
const NEVER_SEEN: &str = "nothing-of-the-kind";

/// What the store's own test checks in its audit log and outbox.
pub struct Evidence {
    pub member: Uuid,
    /// Public ids of the records that went.
    pub deleted: BTreeSet<String>,
    /// Transactions that removed records, each with one audit entry.
    pub entries: i64,
    /// A name no audit entry may hold.
    pub name: &'static str,
}

/// What a change from the web app carries.
pub(super) fn person() -> MutationContext {
    context().with_source(MutationSource::web())
}

/// A member who may change every record, at the web app.
pub(super) fn admin(store: &Arc<dyn ObjectStore>, tenant: Uuid) -> ObjectService {
    admin_as(store, tenant, Uuid::now_v7())
}

fn admin_as(store: &Arc<dyn ObjectStore>, tenant: Uuid, member: Uuid) -> ObjectService {
    service(
        store,
        caller(tenant, member, &ADMIN_PERMISSIONS, &[]).in_person(),
    )
}

pub(super) async fn add(who: &ObjectService, object: &str, values: Value) -> Record {
    who.create_record(object, &body(values), context())
        .await
        .unwrap_or_else(|error| panic!("{object}: {error:?}"))
}

pub(super) async fn delete(who: &ObjectService, object: &str, id: &str) -> Record {
    let record = who.get_record(object, id, false).await.expect("live");
    who.delete_record(object, id, record.version, context())
        .await
        .expect("delete")
}

pub(super) async fn undelete(who: &ObjectService, object: &str, id: &str) -> Record {
    let record = who.get_record(object, id, true).await.expect("in the bin");
    who.undelete_record(object, id, record.version, context())
        .await
        .expect("undelete")
}

/// A record made and deleted at once.
pub(super) async fn binned(who: &ObjectService, object: &str, name: &str) -> Record {
    let made = add(who, object, json!({"name": name})).await;
    delete(who, object, &made.public_id).await
}

pub(super) fn choice(object: &str, record: &Record) -> BinChoice {
    BinChoice {
        object: object.into(),
        public_id: record.public_id.clone(),
        version: record.version,
    }
}

pub(super) fn deletion(object: &str, record: &Record, linked: i64) -> BinDeletion {
    BinDeletion {
        record: choice(object, record),
        linked,
    }
}

pub(super) async fn delete_one(
    who: &ObjectService,
    object: &str,
    record: &Record,
    linked: i64,
) -> Result<i64, BinStays> {
    let done = who
        .delete_from_bin(&[deletion(object, record, linked)], person())
        .await
        .expect("answer");
    assert_eq!(done.records.len(), 1);
    let went = done.records[0].map_or(0, |linked| linked as u64 + 1);
    assert_eq!(done.deleted, went);
    done.records[0]
}

/// Where a record is now.
#[derive(Debug, PartialEq)]
pub(super) enum Place {
    Live,
    Bin,
    Gone,
}

pub(super) async fn place(store: &Arc<dyn ObjectStore>, tenant: Uuid, record: &Record) -> Place {
    let mut tx = store.begin_read(tenant).await.expect("read");
    match tx.record_by_id(record.id).await.expect("record") {
        None => Place::Gone,
        Some(found) if found.deleted_at.is_some() => Place::Bin,
        Some(_) => Place::Live,
    }
}

/// Jobs and crews, each with visits: a visit belongs to one of both.
pub(super) async fn jobs(admin: &ObjectService) {
    for name in ["job", "crew", "visit"] {
        admin
            .create_object(object(name, name), context())
            .await
            .expect(name);
    }
    for (name, target) in [("job", JOB), ("crew", CREW)] {
        let mut master = field(name, FieldType::MasterDetail);
        master.reference_object = Some(target.into());
        admin
            .create_field(VISIT, master, context())
            .await
            .expect("master");
    }
}

pub(super) async fn visit(
    admin: &ObjectService,
    name: &str,
    job: &Record,
    crew: &Record,
) -> Record {
    add(
        admin,
        VISIT,
        json!({"name": name, "custom:job": job.public_id, "custom:crew": crew.public_id}),
    )
    .await
}

/// Installs the tracker plugin and gives its tickets a job to belong to.
pub(super) async fn tickets(
    store: &Arc<dyn ObjectStore>,
    tenant: Uuid,
    admin: &ObjectService,
) -> ObjectService {
    let installer = service(
        store,
        ObjectCaller::plugin_installer(tenant, Uuid::now_v7(), PLUGIN),
    );
    installer
        .install_plugin_objects(&super::plugin_objects::fixture(), context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("on");
    admin
        .create_object(object("job", "Job"), context())
        .await
        .expect("job");
    let mut master = field("job", FieldType::MasterDetail);
    master.reference_object = Some(JOB.into());
    admin
        .create_field(TICKET, master, context())
        .await
        .expect("master");
    installer
}

/// The first batch after `asked`.
pub(super) fn first(asked: &BinContents) -> BinBatch {
    BinBatch {
        cutoff: asked.cutoff,
        count: asked.counts.going,
        fingerprint: Some(asked.fingerprint.clone()),
        cursor: None,
    }
}

/// Empties the bin as the page does and returns each batch.
async fn empty(who: &ObjectService, asked: BinContents) -> Vec<BinEmptied> {
    let mut batches = Vec::new();
    let mut batch = first(&asked);
    loop {
        let done = who.empty_bin(&batch, person()).await.expect("batch");
        batch.count = done.remaining;
        batch.cursor.clone_from(&done.next_cursor);
        batches.push(done);
        if batch.cursor.is_none() {
            return batches;
        }
        assert!(batches.len() < 100, "emptying ends");
    }
}

pub(super) fn assert_conflict<T: std::fmt::Debug>(result: Result<T, ObjectError>, code: &str) {
    assert!(
        matches!(&result, Err(ObjectError::Conflict(found)) if *found == code),
        "{code}: {result:?}"
    );
}

/// Only `records.modify_all`, only in person, and nothing of another
/// workspace: each refusal leaves the bin as it was.
pub async fn who_may(store: Arc<dyn ObjectStore>, tenant: Uuid, other_tenant: Uuid) {
    let admin = admin(&store, tenant);
    let role = Uuid::now_v7();
    let mut note = object("note", "Note");
    note.sharing_model = Some(SharingModel::Private);
    admin.create_object(note, context()).await.expect("note");
    admin
        .set_object_permission(NOTE, role, AccessFlags::FULL, context())
        .await
        .expect("role");
    // The first may do anything with notes, owns this one and deleted it.
    let [owner, viewer, manager] = [
        &[][..],
        &[RECORDS_VIEW_ALL_PERMISSION],
        &[OBJECTS_MANAGE_PERMISSION],
    ]
    .map(|permissions| {
        service(
            &store,
            caller(tenant, Uuid::now_v7(), permissions, &[role]).in_person(),
        )
    });
    // Ids count up in each workspace, so this one keeps the first for the
    // note that the other workspace deletes below.
    let kept = add(&owner, NOTE, json!({"name": "Kept"})).await;
    let gone = binned(&owner, NOTE, "Mine").await;
    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!(asked.counts.going, 1);
    let batch = first(&asked);
    let chosen = [deletion(NOTE, &gone, 0)];
    for who in [&owner, &viewer, &manager] {
        let refused = [
            who.delete_from_bin(&chosen, person()).await.err(),
            who.ask_to_delete_from_bin(&[choice(NOTE, &gone)])
                .await
                .err(),
            who.ask_to_empty_bin().await.err(),
            who.empty_bin(&batch, person()).await.err(),
        ];
        for refusal in refused {
            assert!(
                matches!(refusal, Some(ObjectError::PermissionDenied)),
                "{refusal:?}"
            );
        }
    }
    // The permission is not enough by itself: an API client, a synced
    // phone's token or a job acts for the same member, but not in person.
    let absent = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let assistant = self::admin(&store, tenant).with_assistant_marker(AssistantMarker {
        assistant: Assistant::Siri,
        quick_action: None,
    });
    for who in [&absent, &assistant] {
        let code = "recycle_bin.in_person_only";
        assert_conflict(who.delete_from_bin(&chosen, person()).await, code);
        assert_conflict(
            who.ask_to_delete_from_bin(&[choice(NOTE, &gone)]).await,
            code,
        );
        assert_conflict(who.ask_to_empty_bin().await, code);
        assert_conflict(who.empty_bin(&batch, person()).await, code);
    }
    // A synced phone's own engine refuses whoever asks.
    let phone = self::admin(&store, tenant).with_replica();
    assert_conflict(
        phone.delete_from_bin(&chosen, person()).await,
        "sync.server_only",
    );
    assert_conflict(phone.ask_to_empty_bin().await, "sync.server_only");
    assert_conflict(phone.empty_bin(&batch, person()).await, "sync.server_only");
    assert_eq!(place(&store, tenant, &gone).await, Place::Bin);

    // An administrator of another workspace finds nothing there, and the
    // answer is the same as for an id that never was, or of another type.
    let stranger = self::admin(&store, other_tenant);
    stranger
        .create_object(object("note", "Note"), context())
        .await
        .expect("note");
    let theirs = binned(&stranger, NOTE, "Theirs").await;
    assert_eq!(
        delete_one(&stranger, NOTE, &gone, 0).await,
        Err(BinStays::NotFound)
    );
    let mut unknown = gone.clone();
    unknown.public_id = NEVER_SEEN.into();
    assert_eq!(
        delete_one(&admin, NOTE, &unknown, 0).await,
        Err(BinStays::NotFound)
    );
    admin
        .create_object(object("memo", "Memo"), context())
        .await
        .expect("memo");
    for wrong in ["custom:memo", "custom:never"] {
        assert_eq!(
            delete_one(&admin, wrong, &gone, 0).await,
            Err(BinStays::NotFound)
        );
    }
    let emptied = empty(&stranger, stranger.ask_to_empty_bin().await.expect("asked")).await;
    assert_eq!(emptied.iter().map(|batch| batch.deleted).sum::<u64>(), 1);
    assert_eq!(place(&store, other_tenant, &theirs).await, Place::Gone);
    assert_eq!(theirs.public_id, kept.public_id);
    assert_eq!(place(&store, tenant, &kept).await, Place::Live);
    assert_eq!(place(&store, tenant, &gone).await, Place::Bin);

    // Malformed requests change nothing.
    for request in [
        Vec::new(),
        vec![deletion(NOTE, &gone, 0); 2],
        (0..101)
            .map(|number| {
                let mut other = gone.clone();
                other.public_id = format!("{number}");
                deletion(NOTE, &other, 0)
            })
            .collect(),
        vec![deletion(NOTE, &gone, -1)],
    ] {
        let refused = admin.delete_from_bin(&request, person()).await;
        assert!(
            matches!(refused, Err(ObjectError::Validation(_))),
            "{refused:?}"
        );
    }
    assert_eq!(place(&store, tenant, &gone).await, Place::Bin);
    assert_eq!(delete_one(&admin, NOTE, &gone, 0).await, Ok(0));
}

/// A record goes with every detail the purge would take, at the version and
/// with the linked records the member was shown, once.
pub async fn deleting(store: Arc<dyn ObjectStore>, tenant: Uuid) -> Evidence {
    let member = Uuid::now_v7();
    let admin = admin_as(&store, tenant, member);
    jobs(&admin).await;
    let mut about = field("about", FieldType::Lookup);
    about.reference_object = Some(JOB.into());
    admin
        .create_object(object("note", "Note"), context())
        .await
        .expect("note");
    admin
        .create_field(NOTE, about, context())
        .await
        .expect("lookup");
    let mut deleted = BTreeSet::new();
    let mut entries = 0;

    let boiler = add(&admin, JOB, json!({"name": "Boiler cover"})).await;
    let tap = add(&admin, JOB, json!({"name": "Tap"})).await;
    let north = add(&admin, CREW, json!({"name": "North"})).await;
    let kept = visit(&admin, "Kept", &tap, &north).await;
    let first = visit(&admin, "First", &boiler, &north).await;
    let apart = visit(&admin, "Apart", &boiler, &north).await;
    // One visit went by itself first; the other goes with the job. The
    // note keeps its link, being in the bin before the job.
    delete(&admin, VISIT, &apart.public_id).await;
    let note = add(
        &admin,
        NOTE,
        json!({"name": "Ring back", "custom:about": boiler.public_id}),
    )
    .await;
    let note = delete(&admin, NOTE, &note.public_id).await;
    let boiler = delete(&admin, JOB, &boiler.public_id).await;

    // The bin's row counts what comes back with the job; the question, what
    // goes with it.
    let row = admin
        .bin_records(BinRequest::default())
        .await
        .expect("bin")
        .rows
        .into_iter()
        .find(|row| row.public_id == boiler.public_id)
        .expect("row");
    assert_eq!(row.linked, 1);
    let mut stale = boiler.clone();
    stale.version -= 1;
    let question = admin
        .ask_to_delete_from_bin(&[choice(JOB, &boiler), choice(JOB, &tap), choice(NOTE, &note)])
        .await
        .expect("question");
    assert_eq!(
        question.records,
        [Ok(2), Err(BinStays::Restored), Ok(0)],
        "a live record is not in the bin"
    );
    assert_eq!(question.linked, 2);
    let apart_now = admin
        .get_record(VISIT, &apart.public_id, true)
        .await
        .expect("visit");
    let question = admin
        .ask_to_delete_from_bin(&[choice(JOB, &boiler), choice(VISIT, &apart_now)])
        .await
        .expect("question");
    assert_eq!(question.records, [Ok(2), Ok(0)]);
    assert_eq!(question.linked, 1, "the other visit was chosen itself");
    assert_eq!(place(&store, tenant, &boiler).await, Place::Bin);

    // Not as shown: an older version, or more linked records than told of.
    assert_eq!(
        delete_one(&admin, JOB, &stale, 2).await,
        Err(BinStays::VersionConflict)
    );
    assert_eq!(
        delete_one(&admin, JOB, &boiler, 1).await,
        Err(BinStays::LinkedChanged)
    );
    for record in [&boiler, &first, &apart, &note] {
        assert_eq!(place(&store, tenant, record).await, Place::Bin);
    }

    // The job, then what its going touches: the visit that goes with it,
    // and the note, whose link the engine itself takes away.
    let done = admin
        .delete_from_bin(
            &[
                deletion(JOB, &boiler, 2),
                deletion(VISIT, &apart_now, 0),
                deletion(NOTE, &note, 0),
            ],
            person(),
        )
        .await
        .expect("answer");
    assert_eq!(done.records, [Ok(2), Ok(0), Ok(0)]);
    assert_eq!(done.deleted, 4, "each counted once");
    entries += 2;
    for record in [&boiler, &first, &apart, &note] {
        assert_eq!(place(&store, tenant, record).await, Place::Gone);
        deleted.insert(record.public_id.clone());
    }
    for record in [&tap, &north, &kept] {
        assert_eq!(place(&store, tenant, record).await, Place::Live);
    }
    assert!(admin
        .bin_records(BinRequest::default())
        .await
        .expect("bin")
        .rows
        .is_empty());

    // Asked again, as after an answer that was lost, nothing more happens.
    let again = admin
        .delete_from_bin(
            &[deletion(JOB, &boiler, 2), deletion(NOTE, &note, 0)],
            person(),
        )
        .await
        .expect("answer");
    assert_eq!(
        again.records,
        [Err(BinStays::NotFound), Err(BinStays::NotFound)]
    );
    assert_eq!(again.deleted, 0);

    // A visit goes with either of its two masters, and the other one stays.
    let tap = delete(&admin, JOB, &tap.public_id).await;
    assert_eq!(delete_one(&admin, JOB, &tap, 1).await, Ok(1));
    entries += 1;
    deleted.extend([tap.public_id.clone(), kept.public_id.clone()]);
    assert_eq!(place(&store, tenant, &kept).await, Place::Gone);
    assert_eq!(place(&store, tenant, &north).await, Place::Live);

    // Restored and deleted again: what the member saw is another deletion.
    let seen = binned(&admin, NOTE, "Twice").await;
    undelete(&admin, NOTE, &seen.public_id).await;
    assert_eq!(
        delete_one(&admin, NOTE, &seen, 0).await,
        Err(BinStays::Restored)
    );
    let now = delete(&admin, NOTE, &seen.public_id).await;
    assert_eq!(
        delete_one(&admin, NOTE, &seen, 0).await,
        Err(BinStays::VersionConflict)
    );
    assert_eq!(place(&store, tenant, &now).await, Place::Bin);
    assert_eq!(delete_one(&admin, NOTE, &now, 0).await, Ok(0));
    entries += 1;
    deleted.insert(now.public_id.clone());

    // A record in use that points to one in the bin loses the link as a
    // system edit, as when the purge takes it.
    let shed = add(&admin, JOB, json!({"name": "Shed"})).await;
    let memo = add(
        &admin,
        NOTE,
        json!({"name": "Paint", "custom:about": shed.public_id}),
    )
    .await;
    delete(&admin, NOTE, &memo.public_id).await;
    let shed = delete(&admin, JOB, &shed.public_id).await;
    let memo = undelete(&admin, NOTE, &memo.public_id).await;
    assert_eq!(delete_one(&admin, JOB, &shed, 0).await, Ok(0));
    entries += 1;
    deleted.insert(shed.public_id.clone());
    let after = admin
        .get_record(NOTE, &memo.public_id, false)
        .await
        .expect("memo");
    assert!(after.version > memo.version);
    assert!(!after.values.contains_key("custom:about"));

    Evidence {
        member,
        deleted,
        entries,
        name: "Boiler cover",
    }
}

/// A restore that commits first wins, and one that comes second finds the
/// record gone; at the same moment, exactly one of them happens.
pub async fn races(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    admin
        .create_object(object("note", "Note"), context())
        .await
        .expect("note");
    // The restore has written but not committed when the deletion starts.
    for emptying in [false, true] {
        let gone = binned(&admin, NOTE, "Restored first").await;
        let asked = admin.ask_to_empty_bin().await.expect("question");
        assert_eq!(asked.counts.going, 1);
        let mut restore = store.begin(tenant).await.expect("tx");
        let mut live = gone.clone();
        live.deleted_at = None;
        live.deleted_by = None;
        live.version += 1;
        assert!(restore
            .update_record(&live, gone.version)
            .await
            .expect("restore"));
        let deleting = tokio::spawn({
            let (admin, gone) = (admin.clone(), gone.clone());
            async move {
                if emptying {
                    let batch = first(&asked);
                    match admin.empty_bin(&batch, person()).await {
                        Ok(done) => assert_eq!((done.deleted, done.remaining), (0, 0)),
                        // Where the restore was seen before the count.
                        Err(ObjectError::Conflict(code)) => {
                            assert_eq!(code, "recycle_bin.changed");
                        }
                        Err(error) => panic!("{error:?}"),
                    }
                } else {
                    assert_eq!(
                        delete_one(&admin, NOTE, &gone, 0).await,
                        Err(BinStays::Restored)
                    );
                }
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!deleting.is_finished(), "it waits for the restore");
        restore.commit().await.expect("commit");
        deleting.await.expect("deletion");
        assert_eq!(place(&store, tenant, &gone).await, Place::Live);
    }
    // The deletion has claimed the record when the restore starts.
    let gone = binned(&admin, NOTE, "Deleted first").await;
    let mut claim = store.begin(tenant).await.expect("tx");
    assert!(claim.claim_purge(gone.id, None).await.expect("claim"));
    let restoring = tokio::spawn({
        let (admin, gone) = (admin.clone(), gone.clone());
        async move {
            admin
                .undelete_record(NOTE, &gone.public_id, gone.version, context())
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(claim.purge_records(&[gone.id]).await.expect("gone"), 1);
    claim.commit().await.expect("commit");
    let restored = restoring.await.expect("restore");
    assert!(
        matches!(
            restored,
            Err(ObjectError::NotFound | ObjectError::VersionConflict)
        ),
        "{restored:?}"
    );
    assert_eq!(place(&store, tenant, &gone).await, Place::Gone);

    for number in 0..20 {
        let gone = binned(&admin, NOTE, &format!("Race {number}")).await;
        let restorer = admin.clone();
        let (deleted, restored) = tokio::join!(
            delete_one(&admin, NOTE, &gone, 0),
            restorer.undelete_record(NOTE, &gone.public_id, gone.version, context()),
        );
        let place = place(&store, tenant, &gone).await;
        match (deleted, restored) {
            (Ok(0), Err(ObjectError::NotFound | ObjectError::VersionConflict)) => {
                assert_eq!(place, Place::Gone);
            }
            (Err(BinStays::Restored), Ok(_)) => assert_eq!(place, Place::Live),
            other => panic!("{other:?}, {place:?}"),
        }
    }
}

/// Emptying removes what the question counted: nothing deleted since, and
/// nothing at all when the bin holds something else by then.
pub async fn emptying(store: Arc<dyn ObjectStore>, tenant: Uuid) -> Evidence {
    let member = Uuid::now_v7();
    let admin = admin_as(&store, tenant, member);
    jobs(&admin).await;
    admin
        .create_object(object("note", "Note"), context())
        .await
        .expect("note");
    admin
        .create_object(object("old", "Old"), context())
        .await
        .expect("old");
    let nothing = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!(nothing.counts, BinCounts::default());

    // 99 notes, then a job with three visits, one deleted before it, and
    // more notes: the first batch ends in the middle of the job's records.
    let mut going: Vec<Record> = Vec::new();
    for number in 0..98 {
        going.push(binned(&admin, NOTE, &format!("Before {number}")).await);
    }
    let north = add(&admin, CREW, json!({"name": "North"})).await;
    let roof = add(&admin, JOB, json!({"name": "Roof"})).await;
    let mut visits = Vec::new();
    for name in ["One", "Two", "Three"] {
        visits.push(visit(&admin, name, &roof, &north).await);
    }
    delete(&admin, VISIT, &visits[0].public_id).await;
    let roof = delete(&admin, JOB, &roof.public_id).await;
    going.extend(visits.iter().cloned());
    going.push(roof.clone());
    for number in 0..30 {
        going.push(binned(&admin, NOTE, &format!("After {number}")).await);
    }
    // Records of a deleted object cannot be restored, and go too.
    let old = binned(&admin, "custom:old", "Old").await;
    let (definition, _) = admin
        .list_objects()
        .await
        .expect("objects")
        .into_iter()
        .find(|(object, _)| object.api_name == "custom:old")
        .expect("old");
    admin
        .delete_object("custom:old", definition.version, context())
        .await
        .expect("delete the object");
    going.push(old);

    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!(
        asked.counts,
        BinCounts {
            going: going.len() as i64,
            linked: 2,
            unrestorable: 1,
            staying: 0,
        }
    );
    let opening = first(&asked);

    // The count is made again before anything goes.
    let taken_back = undelete(&admin, NOTE, &going[0].public_id).await;
    assert_conflict(
        admin.empty_bin(&opening, person()).await,
        "recycle_bin.changed",
    );
    for wrong in [opening.count + 1, opening.count - 2, 0] {
        let batch = BinBatch {
            count: wrong,
            ..opening.clone()
        };
        assert_conflict(
            admin.empty_bin(&batch, person()).await,
            "recycle_bin.changed",
        );
    }
    let long_ago = "-9999-01-01T00:00:00Z".parse().expect("a moment");
    let other = BinBatch {
        fingerprint: Some(NEVER_SEEN.into()),
        ..opening.clone()
    };
    assert_conflict(
        admin.empty_bin(&other, person()).await,
        "recycle_bin.changed",
    );
    let mut malformed = vec![
        BinBatch {
            fingerprint: None,
            ..opening.clone()
        },
        BinBatch {
            cutoff: long_ago,
            ..opening.clone()
        },
    ];
    let at = |moment: &str| {
        let token = json!({"t": moment, "i": Uuid::nil(), "f": opening.fingerprint});
        URL_SAFE_NO_PAD.encode(token.to_string())
    };
    // Moments a store cannot compare with, and those no batch can reach.
    for cursor in [
        String::new(),
        "nonsense".into(),
        "e30".into(),
        at("-9999-01-01T00:00:00Z"),
        at("+200000-01-01T00:00:00Z"),
    ] {
        malformed.push(BinBatch {
            cursor: Some(cursor),
            ..opening.clone()
        });
    }
    for batch in malformed {
        let refused = admin.empty_bin(&batch, person()).await;
        assert!(
            matches!(refused, Err(ObjectError::Validation(_))),
            "{batch:?}: {refused:?}"
        );
    }
    for record in &going[1..] {
        assert_eq!(place(&store, tenant, record).await, Place::Bin);
    }

    // Asked again, it is one less. The note restored and deleted again, and
    // another, went after the cut-off and stay.
    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!(asked.counts.going, going.len() as i64 - 1);
    let later = [
        delete(&admin, NOTE, &taken_back.public_id).await,
        binned(&admin, NOTE, "Later").await,
    ];
    let mut batch = first(&asked);
    // A moment that has not come would take what is not deleted yet.
    let ahead = BinBatch {
        cutoff: asked.cutoff + chrono::TimeDelta::hours(1),
        count: asked.counts.going + 2,
        ..batch.clone()
    };
    assert_conflict(
        admin.empty_bin(&ahead, person()).await,
        "recycle_bin.changed",
    );
    let first = admin.empty_bin(&batch, person()).await.expect("first");
    assert!(
        (100..=104).contains(&first.deleted),
        "about a hundred: {first:?}"
    );
    assert_eq!(
        first.remaining,
        asked.counts.going - first.deleted as i64,
        "{first:?}"
    );
    // The job and its visits are in the bin together or gone together, so
    // stopping here loses nothing of a job that can still be restored.
    let mut places = BTreeSet::new();
    for record in visits.iter().chain([&roof]) {
        places.insert(format!("{:?}", place(&store, tenant, record).await));
    }
    assert_eq!(places.len(), 1, "{places:?}");
    // An answer that was lost: the same request finds another count.
    assert_conflict(
        admin.empty_bin(&batch, person()).await,
        "recycle_bin.changed",
    );

    // More than the last answer said remain, for one a clock set back.
    let mut tx = store.begin(tenant).await.expect("tx");
    let mut early = tx
        .record_by_id(later[1].id)
        .await
        .expect("read")
        .expect("later");
    let (version, deleted_at) = (early.version, early.deleted_at);
    early.deleted_at = Some(asked.cutoff - chrono::TimeDelta::milliseconds(1));
    assert!(tx.update_record(&early, version).await.expect("early"));
    tx.commit().await.expect("commit");
    batch.count = first.remaining;
    batch.cursor.clone_from(&first.next_cursor);
    assert!(batch.cursor.is_some());
    assert_conflict(
        admin.empty_bin(&batch, person()).await,
        "recycle_bin.changed",
    );
    let mut tx = store.begin(tenant).await.expect("tx");
    early.deleted_at = deleted_at;
    assert!(tx.update_record(&early, version).await.expect("as it was"));
    tx.commit().await.expect("commit");

    let second = admin.empty_bin(&batch, person()).await.expect("second");
    assert_eq!(second.next_cursor, None);
    assert_eq!(second.remaining, 0);
    // The count was what went.
    assert_eq!(
        (first.deleted + second.deleted) as i64,
        asked.counts.going,
        "{first:?} {second:?}"
    );
    let mut deleted = BTreeSet::new();
    for record in &going[1..] {
        assert_eq!(place(&store, tenant, record).await, Place::Gone);
        deleted.insert(record.public_id.clone());
    }
    for record in &later {
        assert_eq!(place(&store, tenant, record).await, Place::Bin);
    }
    assert_eq!(place(&store, tenant, &north).await, Place::Live);
    // The last batch asked for again finds another bin than it was told of.
    assert_conflict(
        admin.empty_bin(&batch, person()).await,
        "recycle_bin.changed",
    );
    Evidence {
        member,
        deleted,
        entries: 2,
        name: "Roof",
    }
}

/// What a turned-off feature hides, or is tied to it, is refused and
/// reported, and a hundred of them do not stop the rest.
pub async fn staying(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    let installer = tickets(&store, tenant, &admin).await;
    let mut tied = Vec::new();
    for number in 0..105 {
        let job = add(&admin, JOB, json!({"name": format!("Tied {number}")})).await;
        let ticket = add(
            &admin,
            TICKET,
            json!({"name": "Slates", "custom:job": job.public_id}),
        )
        .await;
        let job = delete(&admin, JOB, &job.public_id).await;
        tied.push((job, ticket));
    }
    let mut free = Vec::new();
    for number in 0..5 {
        free.push(binned(&admin, JOB, &format!("Free {number}")).await);
    }
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");

    let (job, ticket) = &tied[0];
    let question = admin
        .ask_to_delete_from_bin(&[choice(JOB, job), choice(TICKET, ticket)])
        .await
        .expect("question");
    assert_eq!(
        question.records,
        [Err(BinStays::FeatureOff), Err(BinStays::NotFound)],
        "the feature's own records are not listed"
    );
    let done = admin
        .delete_from_bin(
            &[deletion(JOB, job, 1), deletion(JOB, &free[0], 0)],
            person(),
        )
        .await
        .expect("answer");
    assert_eq!(done.records, [Err(BinStays::FeatureOff), Ok(0)]);
    assert_eq!(done.deleted, 1);

    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!((asked.counts.going, asked.counts.staying), (4, 210));
    let batches = empty(&admin, asked).await;
    assert_eq!(batches.iter().map(|batch| batch.deleted).sum::<u64>(), 4);
    assert_eq!(
        batches.iter().map(|batch| batch.feature_off).sum::<u64>(),
        210
    );
    for record in &free {
        assert_eq!(place(&store, tenant, record).await, Place::Gone);
    }
    for (job, ticket) in &tied {
        assert_eq!(place(&store, tenant, job).await, Place::Bin);
        assert_eq!(place(&store, tenant, ticket).await, Place::Bin);
    }

    // Turned on after the question, they are more than it said.
    let asked = admin.ask_to_empty_bin().await.expect("question");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("on");
    let batch = first(&asked);
    assert_conflict(
        admin.empty_bin(&batch, person()).await,
        "recycle_bin.changed",
    );
    // Turned off after the question, they stay.
    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!((asked.counts.going, asked.counts.linked), (210, 105));
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");
    let batch = first(&asked);
    assert_conflict(
        admin.empty_bin(&batch, person()).await,
        "recycle_bin.changed",
    );
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("on");
    let batches = empty(&admin, asked).await;
    assert_eq!(batches.iter().map(|batch| batch.deleted).sum::<u64>(), 210);
    assert_eq!(batches.last().expect("last").remaining, 0);
}

/// Checks the audit entries, as actor and metadata, and the events the store
/// kept for `report`.
pub fn check_evidence(report: &Evidence, audits: Vec<(Option<Uuid>, Value)>, events: Vec<Value>) {
    assert_eq!(audits.len() as i64, report.entries);
    let mut named = Vec::new();
    for (actor, metadata) in &audits {
        assert_eq!(*actor, Some(report.member), "{metadata}");
        assert_eq!(metadata["source"]["kind"], "web", "{metadata}");
        assert!(!metadata.to_string().contains(report.name), "{metadata}");
        let ids: Vec<String> = metadata["records"]
            .as_object()
            .expect("records")
            .values()
            .flat_map(|ids| ids.as_array().expect("ids"))
            .map(|id| id.as_str().expect("id").to_owned())
            .collect();
        assert_eq!(metadata["deleted"], ids.len(), "{metadata}");
        named.extend(ids);
    }
    assert_eq!(named.len(), report.deleted.len(), "no record named twice");
    assert_eq!(named.into_iter().collect::<BTreeSet<_>>(), report.deleted);
    let told: Vec<&str> = events
        .iter()
        .map(|event| {
            assert_eq!(event["payload"]["source"], "web", "{event}");
            assert_eq!(event["actor_id"], json!(report.member), "{event}");
            event["payload"]["entity_id"].as_str().expect("id")
        })
        .collect();
    assert_eq!(told.len(), report.deleted.len(), "one event each");
    assert_eq!(
        told.into_iter().map(str::to_owned).collect::<BTreeSet<_>>(),
        report.deleted
    );
}

/// How many rows the one recycle bin shows the caller.
async fn rows(who: &ObjectService) -> usize {
    let page = who.bin_records(super::one_bin::everything()).await;
    page.expect("the list").rows.len()
}

/// A detail in the bin whose master the administrator is not shown, since
/// the workspace deleted the master's object: it is a record of its own,
/// counted as one, and goes only when it is chosen or counted itself.
pub async fn unshown_master(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = admin(&store, tenant);
    for name in ["cover", "call"] {
        admin
            .create_object(object(name, name), context())
            .await
            .expect(name);
    }
    let mut master = field("cover", FieldType::MasterDetail);
    master.reference_object = Some("custom:cover".into());
    let master = admin
        .create_field("custom:call", master, context())
        .await
        .expect("master");
    let mut masters = Vec::new();
    let mut details = Vec::new();
    for number in 0..2 {
        let cover = add(&admin, "custom:cover", json!({"name": "Cover"})).await;
        let call = add(
            &admin,
            "custom:call",
            json!({"name": format!("Call {number}"), "custom:cover": cover.public_id}),
        )
        .await;
        masters.push(delete(&admin, "custom:cover", &cover.public_id).await);
        details.push(
            admin
                .get_record("custom:call", &call.public_id, true)
                .await
                .expect("went with it"),
        );
    }
    // While the master is shown, its details are counted as going with it.
    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!((asked.counts.going, asked.counts.linked), (4, 2));
    assert_eq!(rows(&admin).await, 2);

    admin
        .delete_field("custom:call", "custom:cover", master.version, context())
        .await
        .expect("the field");
    let (cover, _) = admin
        .list_objects()
        .await
        .expect("objects")
        .into_iter()
        .find(|(object, _)| object.api_name == "custom:cover")
        .expect("cover");
    admin
        .delete_object("custom:cover", cover.version, context())
        .await
        .expect("the object");
    let asked = admin.ask_to_empty_bin().await.expect("question");
    assert_eq!(
        asked.counts,
        BinCounts {
            going: 4,
            linked: 0,
            unrestorable: 2,
            staying: 0,
        }
    );
    // As the list has it: each detail in a row of its own.
    assert_eq!(rows(&admin).await, 2);
    // The master cannot be chosen, so nothing goes on its account.
    assert_eq!(
        delete_one(&admin, "custom:cover", &masters[0], 1).await,
        Err(BinStays::NotFound)
    );
    assert_eq!(place(&store, tenant, &details[0]).await, Place::Bin);
    // The detail can, and leaves the master where it is.
    assert_eq!(
        delete_one(&admin, "custom:call", &details[0], 0).await,
        Ok(0)
    );
    assert_eq!(place(&store, tenant, &details[0]).await, Place::Gone);
    assert_eq!(place(&store, tenant, &masters[0]).await, Place::Bin);

    let asked = admin.ask_to_empty_bin().await.expect("question");
    let (going, linked) = (asked.counts.going, asked.counts.linked);
    assert_eq!((going, linked, asked.counts.unrestorable), (3, 0, 2));
    assert_eq!(rows(&admin).await, 1);
    let batches = empty(&admin, asked).await;
    assert_eq!(batches.iter().map(|batch| batch.deleted).sum::<u64>(), 3);
    for record in masters.iter().chain(&details) {
        assert_eq!(place(&store, tenant, record).await, Place::Gone);
    }
}
