//! The workspace's one recycle bin (ADR 0056): who sees which row, and that
//! nothing hints at the rows they do not.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::query::bin::BinSort;
use platform_objects::service::ListRecords;
use platform_objects::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

const MEMBER: AccessFlags = AccessFlags {
    read: true,
    create: true,
    edit: true,
    delete: true,
    view_all: false,
    modify_all: false,
    customise: false,
};
const PLUGIN: &str = "example.tracker";
const TICKET: &str = "example.tracker:ticket";
const OTHER: &str = "example.tracker:milestone";
const SEE_LINK: &str = "custom.links.read";

fn master(name: &str, target: &str) -> CreateField {
    let mut definition = field(name, FieldType::MasterDetail);
    definition.reference_object = Some(target.into());
    definition
}

async fn add(who: &ObjectService, object: &str, values: Value) -> Record {
    who.create_record(object, &body(values), context())
        .await
        .unwrap_or_else(|error| panic!("{object}: {error:?}"))
}

async fn delete(who: &ObjectService, object: &str, id: &str) -> Record {
    let record = who.get_record(object, id, false).await.expect("live");
    who.delete_record(object, id, record.version, context())
        .await
        .expect("delete")
}

async fn undelete(who: &ObjectService, object: &str, id: &str) -> Record {
    let record = who.get_record(object, id, true).await.expect("in the bin");
    who.undelete_record(object, id, record.version, context())
        .await
        .expect("undelete")
}

pub fn everything() -> BinRequest {
    BinRequest {
        limit: Some(200),
        ..BinRequest::default()
    }
}

async fn rows(who: &ObjectService) -> Vec<BinRow> {
    let page = who.bin_records(everything()).await.expect("bin");
    assert_eq!(page.next_cursor, None);
    page.rows
}

async fn row(who: &ObjectService, name: &str) -> Option<BinRow> {
    rows(who).await.into_iter().find(|row| row.name == name)
}

fn names(rows: &[BinRow]) -> BTreeSet<String> {
    rows.iter().map(|row| row.name.clone()).collect()
}

/// Every row by following cursors, `limit` at a time. No page but the last
/// may be short: that would say something was left out of it.
pub async fn paged(who: &ObjectService, request: &BinRequest, limit: u16) -> Vec<BinRow> {
    let mut found = Vec::new();
    let mut cursor = None;
    loop {
        let page = who
            .bin_records(BinRequest {
                cursor: cursor.clone(),
                limit: Some(limit),
                ..request.clone()
            })
            .await
            .expect("page");
        let short = page.rows.len() < usize::from(limit);
        found.extend(page.rows);
        cursor = page.next_cursor;
        if cursor.is_none() {
            return found;
        }
        assert!(!short, "a short page with a cursor");
        assert!(found.len() < 1_000, "the list ends");
    }
}

/// Deletes a workspace's records and checks that each member then finds in
/// the bin exactly the records they could read while they were live.
pub async fn sharing(store: Arc<dyn ObjectStore>, tenant: Uuid, other_tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let [role, crew, reader, lines_only] = std::array::from_fn(|_| Uuid::now_v7());
    let [ana_id, ben_id, cy_id] = std::array::from_fn(|_| Uuid::now_v7());
    let ben = service(&store, caller(tenant, ben_id, &[], &[role]));
    let ana = service(
        &store,
        caller(tenant, ana_id, &[], &[role]).with_reports(vec![ben_id]),
    );
    let cy = service(&store, caller(tenant, cy_id, &[], &[role, crew]));
    let viewer = service(
        &store,
        caller(tenant, Uuid::now_v7(), &[RECORDS_VIEW_ALL_PERMISSION], &[]),
    );
    let only_reads = service(&store, caller(tenant, Uuid::now_v7(), &[], &[reader]));
    // May use lines, but reads no accounts, so no lines either.
    let no_master = service(&store, caller(tenant, Uuid::now_v7(), &[], &[lines_only]));
    let nobody = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));

    for (name, model, hierarchy) in [
        ("account", SharingModel::Private, true),
        ("case", SharingModel::Private, false),
        ("notice", SharingModel::Read, true),
        ("board", SharingModel::ReadWrite, true),
        ("secret", SharingModel::Private, true),
        ("line", SharingModel::Private, true),
        ("minute", SharingModel::Private, true),
        ("pin", SharingModel::Private, true),
    ] {
        let mut definition = object(name, name);
        definition.sharing_model = Some(model);
        definition.grant_hierarchy = Some(hierarchy);
        admin
            .create_object(definition, context())
            .await
            .expect(name);
    }
    for (detail, target) in [
        ("custom:line", "custom:account"),
        ("custom:minute", "custom:case"),
        ("custom:pin", "custom:board"),
    ] {
        admin
            .create_field(detail, master("of", target), context())
            .await
            .expect(detail);
    }
    let objects = [
        "account", "case", "notice", "board", "secret", "line", "minute", "pin",
    ]
    .map(|name| format!("custom:{name}"));
    for object in &objects {
        if object == "custom:secret" {
            continue;
        }
        admin
            .set_object_permission(object, role, MEMBER, context())
            .await
            .expect("members");
        let read = AccessFlags {
            read: true,
            ..AccessFlags::default()
        };
        if object != "custom:pin" {
            admin
                .set_object_permission(object, reader, read, context())
                .await
                .expect("readers");
        }
        if object == "custom:line" {
            admin
                .set_object_permission(object, lines_only, MEMBER, context())
                .await
                .expect("lines only");
        }
    }

    // Records of each member, private or not, some shared, with details.
    let mut made: Vec<(String, String, bool)> = Vec::new();
    for (who, by) in [(&ana, "ana"), (&ben, "ben"), (&cy, "cy")] {
        for object in ["account", "case", "notice", "board"] {
            for number in 0..3 {
                let name = format!("{by} {object} {number}");
                let api_name = format!("custom:{object}");
                let record = add(who, &api_name, json!({"name": name})).await;
                if object != "notice" && object != "board" {
                    let (kind, grantee) = match number {
                        1 => (GranteeKind::User, cy_id),
                        2 => (GranteeKind::Role, crew),
                        _ => (GranteeKind::User, Uuid::now_v7()),
                    };
                    if !(by == "cy" && number == 1) {
                        who.share_record(
                            &api_name,
                            &record.public_id,
                            kind,
                            grantee,
                            ShareAccess::Read,
                            context(),
                        )
                        .await
                        .expect("share");
                    }
                }
                let detail = match object {
                    "account" => "line",
                    "case" => "minute",
                    "board" => "pin",
                    _ => {
                        made.push((api_name, record.public_id, false));
                        continue;
                    }
                };
                let api = format!("custom:{detail}");
                let line = add(
                    who,
                    &api,
                    json!({"name": format!("{name} {detail}"), "custom:of": record.public_id}),
                )
                .await;
                made.push((api, line.public_id, true));
                made.push((api_name, record.public_id, false));
            }
        }
    }
    let secret = add(&admin, "custom:secret", json!({"name": "secret"})).await;
    made.push(("custom:secret".into(), secret.public_id, false));

    let members: [(&str, &ObjectService); 8] = [
        ("admin", &admin),
        ("ana", &ana),
        ("ben", &ben),
        ("cy", &cy),
        ("viewer", &viewer),
        ("reader", &only_reads),
        ("no master", &no_master),
        ("nobody", &nobody),
    ];
    let mut live: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    let mut types: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (who, member) in members {
        for object in &objects {
            let Ok(page) = member
                .list_records(
                    object,
                    ListRecords {
                        limit: Some(200),
                        ..ListRecords::default()
                    },
                )
                .await
            else {
                continue;
            };
            if !page.records.is_empty() {
                types.entry(who).or_default().insert(object.clone());
            }
            live.entry(who)
                .or_default()
                .extend(page.records.into_iter().map(|record| record.name));
        }
        assert!(rows(member).await.is_empty(), "nothing is deleted yet");
        assert!(member.bin_types().await.expect("types").is_empty());
    }
    assert_eq!(live["admin"].len(), made.len());
    assert_eq!(live["admin"], live["viewer"]);
    assert!(live["ana"].len() > live["ben"].len() && live["cy"].len() > live["ben"].len());
    assert!(!live.contains_key("nobody") && !live.contains_key("no master"));

    // Details go first, each by itself, so that every record has a row;
    // their masters are then in the bin too.
    made.sort_by_key(|(_, _, detail)| !detail);
    for (object, id, _) in &made {
        delete(&admin, object, id).await;
    }
    for (who, member) in members {
        let seen = live.get(who).cloned().unwrap_or_default();
        let found = rows(member).await;
        assert_eq!(names(&found), seen, "{who}");
        assert_eq!(found.len(), seen.len(), "{who}: no row twice");
        let listed: BTreeSet<String> = member
            .bin_types()
            .await
            .expect("types")
            .into_iter()
            .map(|kind| kind.object)
            .collect();
        assert_eq!(listed, types.get(who).cloned().unwrap_or_default(), "{who}");
        for sort in [BinSort::Latest, BinSort::Oldest, BinSort::Name] {
            for limit in [1, 7] {
                let request = BinRequest {
                    sort,
                    ..BinRequest::default()
                };
                let pages = paged(member, &request, limit).await;
                assert_eq!(names(&pages), seen, "{who} {sort:?} {limit}");
                assert_eq!(pages.len(), seen.len(), "{who} {sort:?} {limit}");
            }
        }
        // A search finds what a look through the rows finds.
        let search = BinRequest {
            search: Some(" BEN ".into()),
            ..everything()
        };
        let matching: BTreeSet<String> = seen
            .iter()
            .filter(|name| name.contains("ben"))
            .cloned()
            .collect();
        let page = member.bin_records(search).await.expect("search");
        assert_eq!(names(&page.rows), matching, "{who}");
        assert_eq!(page.next_cursor, None);
        // One type, and the same refusal for each one with no answer.
        for object in &objects {
            let request = BinRequest {
                object: Some(object.clone()),
                ..everything()
            };
            let result = member.bin_records(request).await;
            let readable = member
                .list_records(object, ListRecords::default())
                .await
                .is_ok();
            match result {
                Ok(page) => {
                    assert!(readable, "{who} {object}");
                    let expected: BTreeSet<String> = found
                        .iter()
                        .filter(|row| row.object == *object)
                        .map(|row| row.name.clone())
                        .collect();
                    assert_eq!(names(&page.rows), expected, "{who} {object}");
                }
                Err(error) => {
                    assert!(!readable, "{who} {object}");
                    assert!(matches!(error, ObjectError::NotFound), "{error:?}");
                }
            }
        }
        // Restore is offered where the member may delete.
        for row in found {
            if row.belongs_to.is_some() {
                assert!(!row.can_restore);
                continue;
            }
            let own = row.name.starts_with(who);
            let reports = who == "ana" && row.name.starts_with("ben") && !row.name.contains("case");
            assert_eq!(
                row.can_restore,
                who == "admin" || own || reports,
                "{who} {}",
                row.name
            );
        }
    }

    // Having deleted a record gives no right to see it: ana deleted ben's,
    // then stopped being his manager.
    let handed = add(&ben, "custom:account", json!({"name": "handed over"})).await;
    delete(&ana, "custom:account", &handed.public_id).await;
    let mine = BinRequest {
        deleted_by_me: true,
        ..everything()
    };
    let page = ana.bin_records(mine.clone()).await.expect("mine");
    assert_eq!(names(&page.rows), ["handed over".to_owned()].into());
    assert_eq!(page.rows[0].deleted_by, Some(ana_id));
    let moved = service(&store, caller(tenant, ana_id, &[], &[role]));
    assert!(moved
        .bin_records(mine.clone())
        .await
        .expect("mine")
        .rows
        .is_empty());
    assert!(row(&moved, "handed over").await.is_none());
    // Its owner sees it, and not among those he deleted.
    assert!(row(&ben, "handed over").await.is_some());
    assert!(ben.bin_records(mine).await.expect("mine").rows.is_empty());

    // An unknown type, one nobody lets the member read, and one of another
    // workspace answer alike, and so does an id of each kind.
    let elsewhere = service(
        &store,
        caller(other_tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    elsewhere
        .create_object(object("foreign", "Foreign"), context())
        .await
        .expect("foreign");
    let foreign = add(&elsewhere, "custom:foreign", json!({"name": "foreign"})).await;
    delete(&elsewhere, "custom:foreign", &foreign.public_id).await;
    assert_eq!(rows(&elsewhere).await.len(), 1, "only its own workspace's");
    for kind in ["custom:nothing", "custom:secret", "custom:foreign", ""] {
        let refused = ben
            .bin_records(BinRequest {
                object: Some(kind.into()),
                ..everything()
            })
            .await
            .expect_err(kind);
        assert_eq!(format!("{refused:?}"), "NotFound", "{kind}");
    }
    let hidden = rows(&admin)
        .await
        .into_iter()
        .find(|row| row.name == "ana account 0")
        .expect("ana's");
    let of_another_type = rows(&ben)
        .await
        .into_iter()
        .find(|row| row.name == "ben case 0")
        .expect("ben's");
    for id in [
        "zzz0000000000000AA",
        &hidden.public_id,
        &of_another_type.public_id,
        &foreign.public_id,
    ] {
        let refused = ben
            .undelete_record("custom:account", id, 2, context())
            .await
            .expect_err(id);
        assert_eq!(format!("{refused:?}"), "NotFound", "{id}");
    }

    // What a request may not ask.
    for (request, code) in [
        (
            BinRequest {
                limit: Some(0),
                ..BinRequest::default()
            },
            "records.limit_invalid",
        ),
        (
            BinRequest {
                limit: Some(201),
                ..BinRequest::default()
            },
            "records.limit_invalid",
        ),
        (
            BinRequest {
                search: Some("x".repeat(101)),
                ..BinRequest::default()
            },
            "records.search_too_long",
        ),
        (
            BinRequest {
                cursor: Some("rubbish".into()),
                ..BinRequest::default()
            },
            "records.cursor_invalid",
        ),
    ] {
        let refused = ben.bin_records(request).await.expect_err(code);
        assert_eq!(super::codes(&refused), [code]);
    }
    let cursor = ben
        .bin_records(BinRequest {
            limit: Some(1),
            ..BinRequest::default()
        })
        .await
        .expect("page")
        .next_cursor;
    let refused = ben
        .bin_records(BinRequest {
            cursor,
            sort: BinSort::Name,
            ..BinRequest::default()
        })
        .await
        .expect_err("a cursor of another order");
    assert_eq!(super::codes(&refused), ["records.cursor_invalid"]);
}

/// Details of masters in the bin, what is said of the master, and linked
/// counts.
pub async fn details(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin_id = Uuid::now_v7();
    let mut admin_holds = ADMIN_PERMISSIONS.to_vec();
    admin_holds.push(SEE_LINK);
    let admin = service(&store, caller(tenant, admin_id, &admin_holds, &[]));
    let role = Uuid::now_v7();
    let no_delete = Uuid::now_v7();
    let [ana_id, cy_id] = std::array::from_fn(|_| Uuid::now_v7());
    let ana = service(&store, caller(tenant, ana_id, &[SEE_LINK], &[role]));
    // As ana, without the permission to read the link to the plan.
    let blind = service(&store, caller(tenant, ana_id, &[], &[role]));
    // As ana, but may not delete plans.
    let keeps = service(&store, caller(tenant, ana_id, &[SEE_LINK], &[no_delete]));
    let cy = service(&store, caller(tenant, cy_id, &[SEE_LINK], &[role]));

    for name in ["plan", "venue"] {
        let mut definition = object(name, name);
        definition.sharing_model = Some(SharingModel::Private);
        admin
            .create_object(definition, context())
            .await
            .expect(name);
    }
    for name in ["visit", "booking"] {
        admin
            .create_object(object(name, name), context())
            .await
            .expect(name);
    }
    let mut protected = master("plan", "custom:plan");
    protected.read_permission = Some(SEE_LINK.into());
    admin
        .create_field("custom:visit", protected, context())
        .await
        .expect("visit.plan");
    for (name, target) in [("plan", "custom:plan"), ("venue", "custom:venue")] {
        admin
            .create_field("custom:booking", master(name, target), context())
            .await
            .expect(name);
    }
    for object in [
        "custom:plan",
        "custom:venue",
        "custom:visit",
        "custom:booking",
    ] {
        admin
            .set_object_permission(object, role, MEMBER, context())
            .await
            .expect("members");
        let flags = AccessFlags {
            delete: object != "custom:plan",
            ..MEMBER
        };
        admin
            .set_object_permission(object, no_delete, flags, context())
            .await
            .expect("no delete");
    }

    // Boiler cover has three visits. One goes by itself, then the plan
    // takes the other two and a booking.
    let plan = add(&ana, "custom:plan", json!({"name": "Boiler cover"})).await;
    let venue = add(&cy, "custom:venue", json!({"name": "Hall"})).await;
    for name in ["January", "June", "October"] {
        add(
            &ana,
            "custom:visit",
            json!({"name": name, "custom:plan": plan.public_id}),
        )
        .await;
    }
    let booking = add(
        &admin,
        "custom:booking",
        json!({"name": "Both", "custom:plan": plan.public_id, "custom:venue": venue.public_id}),
    )
    .await;
    let visits = ana
        .list_records("custom:visit", ListRecords::default())
        .await
        .expect("visits")
        .records;
    let january = visits
        .iter()
        .find(|visit| visit.name == "January")
        .expect("January")
        .public_id
        .clone();
    delete(&ana, "custom:visit", &january).await;
    let alone = row(&ana, "January").await.expect("January");
    assert!(alone.can_restore && alone.belongs_to.is_none() && alone.linked == 0);
    assert_eq!(
        (alone.object.as_str(), alone.label.as_str()),
        ("custom:visit", "visit")
    );
    assert_eq!(
        alone.kept,
        Kept::Until(alone.deleted_at + chrono::TimeDelta::days(15))
    );

    let gone = delete(&ana, "custom:plan", &plan.public_id).await;
    let found = rows(&ana).await;
    assert_eq!(
        names(&found),
        ["January", "Boiler cover"].map(String::from).into(),
        "what went with the plan has no row"
    );
    let boiler = row(&ana, "Boiler cover").await.expect("plan");
    assert_eq!(boiler.linked, 3, "two visits and the booking");
    assert!(boiler.can_restore && boiler.belongs_to.is_none());
    assert_eq!(boiler.version, gone.version);
    let alone = row(&ana, "January").await.expect("January");
    assert!(!alone.can_restore);
    assert_eq!(
        alone.belongs_to,
        Some(BelongsTo::Restorable {
            public_id: plan.public_id.clone(),
            object: "custom:plan".into(),
            label: "plan".into(),
            name: "Boiler cover".into(),
            version: gone.version,
        })
    );
    // Named only to whoever reads the link and may restore the plan.
    for (who, member) in [("blind", &blind), ("keeps", &keeps)] {
        let alone = row(member, "January").await.expect(who);
        assert!(!alone.can_restore, "{who}");
        assert_eq!(alone.belongs_to, Some(BelongsTo::Unnamed), "{who}");
    }
    let boiler = row(&keeps, "Boiler cover").await.expect("plan");
    assert!(!boiler.can_restore);
    assert_eq!(boiler.linked, 3);
    // The booking follows the plan, its first master, so cy, who owns the
    // hall, sees nothing of it: no row, no type.
    assert!(rows(&cy).await.is_empty());
    assert!(cy.bin_types().await.expect("types").is_empty());
    // One object's rows still count the linked ones of others.
    let only = ana
        .bin_records(BinRequest {
            object: Some("custom:plan".into()),
            ..everything()
        })
        .await
        .expect("plans");
    assert_eq!(only.rows[0].linked, 3);

    // The hall goes too. Restoring the plan leaves the booking waiting for
    // it: without a row for those who see the hall's.
    delete(&cy, "custom:venue", &venue.public_id).await;
    let hall = row(&cy, "Hall").await.expect("hall");
    assert_eq!(hall.linked, 0, "the booking went with the plan");
    undelete(&ana, "custom:plan", &plan.public_id).await;
    let alone = row(&ana, "January").await.expect("January");
    assert!(alone.can_restore && alone.belongs_to.is_none());
    let waits = row(&ana, "Both").await.expect("ana sees no hall");
    assert_eq!(waits.belongs_to, Some(BelongsTo::Unnamed));
    assert!(!waits.can_restore);
    assert!(row(&admin, "Both").await.is_none());
    // A linked record is counted only for those who read it.
    assert_eq!(row(&admin, "Hall").await.expect("hall").linked, 1);
    assert_eq!(row(&cy, "Hall").await.expect("hall").linked, 0);
    let back = undelete(&admin, "custom:venue", &venue.public_id).await;
    assert_eq!(back.deleted_by, None);
    assert!(admin
        .get_record("custom:booking", &booking.public_id, false)
        .await
        .is_ok());

    // Both masters deleted after it: restoring one would not bring it back,
    // so neither is named.
    delete(&admin, "custom:booking", &booking.public_id).await;
    delete(&admin, "custom:venue", &venue.public_id).await;
    let waits = row(&admin, "Both").await.expect("booking");
    assert!(matches!(
        waits.belongs_to,
        Some(BelongsTo::Restorable { ref name, .. }) if name == "Hall"
    ));
    let waits = row(&ana, "Both").await.expect("booking");
    assert_eq!(
        waits.belongs_to,
        Some(BelongsTo::Unnamed),
        "ana reads the booking through her plan, not cy's hall"
    );
    delete(&admin, "custom:plan", &plan.public_id).await;
    let waits = row(&admin, "Both").await.expect("booking");
    assert_eq!(waits.belongs_to, Some(BelongsTo::Unnamed));
    assert!(!waits.can_restore);
}

/// Who deleted a record: kept through edits in the bin, cleared by a
/// restore, and set again by the next deletion.
pub async fn deleter(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let [first_id, second_id] = std::array::from_fn(|_| Uuid::now_v7());
    let first = service(&store, caller(tenant, first_id, &ADMIN_PERMISSIONS, &[]));
    let second = service(&store, caller(tenant, second_id, &ADMIN_PERMISSIONS, &[]));
    for name in ["plan", "visit"] {
        first
            .create_object(object(name, name), context())
            .await
            .expect(name);
    }
    first
        .create_field("custom:visit", master("plan", "custom:plan"), context())
        .await
        .expect("master");
    let plan = add(&first, "custom:plan", json!({"name": "Cover"})).await;
    let visit = add(
        &first,
        "custom:visit",
        json!({"name": "June", "custom:plan": plan.public_id}),
    )
    .await;
    assert_eq!(plan.deleted_by, None);
    for (who, id) in [(&first, first_id), (&second, second_id)] {
        let gone = delete(who, "custom:plan", &plan.public_id).await;
        assert_eq!(gone.deleted_by, Some(id));
        let cascaded = who
            .get_record("custom:visit", &visit.public_id, true)
            .await
            .expect("visit");
        assert_eq!(cascaded.deleted_by, Some(id));
        assert_eq!(row(who, "Cover").await.expect("row").deleted_by, Some(id));
        let back = undelete(&first, "custom:plan", &plan.public_id).await;
        assert_eq!((back.deleted_by, back.deleted_at), (None, None));
        let cascaded = who
            .get_record("custom:visit", &visit.public_id, false)
            .await
            .expect("visit");
        assert_eq!(cascaded.deleted_by, None);
    }
    // A system edit in the bin replaces `updated_by` only.
    let gone = delete(&second, "custom:plan", &plan.public_id).await;
    let mut tx = store.begin(tenant).await.expect("tx");
    let mut edited = tx
        .record_by_id(gone.id)
        .await
        .expect("read")
        .expect("record");
    edited.updated_by = None;
    edited.version += 1;
    assert!(tx.update_record(&edited, gone.version).await.expect("edit"));
    tx.commit().await.expect("commit");
    assert_eq!(
        row(&first, "Cover").await.expect("row").deleted_by,
        Some(second_id)
    );
}

/// Records deleted at one moment, or of one name, are each listed once
/// however they fall on pages.
pub async fn ties(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let role = Uuid::now_v7();
    let ben = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    for name in ["left", "right"] {
        let mut definition = object(name, name);
        definition.sharing_model = Some(SharingModel::Private);
        admin
            .create_object(definition, context())
            .await
            .expect(name);
        admin
            .set_object_permission(&format!("custom:{name}"), role, MEMBER, context())
            .await
            .expect("members");
    }
    let moment = chrono::Utc::now() - chrono::TimeDelta::hours(1);
    let moment = chrono::DateTime::from_timestamp_micros(moment.timestamp_micros()).expect("time");
    for number in 0..12 {
        // Half of them ben's, in between the others.
        let who = if number % 2 == 0 { &ben } else { &admin };
        let api_name = ["custom:left", "custom:right"][number / 6];
        let record = add(who, api_name, json!({"name": "Same"})).await;
        let gone = delete(who, api_name, &record.public_id).await;
        let mut tx = store.begin(tenant).await.expect("tx");
        let mut moved = tx
            .record_by_id(gone.id)
            .await
            .expect("read")
            .expect("record");
        moved.deleted_at = Some(moment);
        assert!(tx.update_record(&moved, gone.version).await.expect("move"));
        tx.commit().await.expect("commit");
    }
    for (who, count) in [(&admin, 12), (&ben, 6)] {
        for sort in [BinSort::Latest, BinSort::Oldest, BinSort::Name] {
            for search in [None, Some("same".to_owned())] {
                let request = BinRequest {
                    sort,
                    search,
                    ..BinRequest::default()
                };
                for limit in [1, 5, 6] {
                    let found = paged(who, &request, limit).await;
                    let ids: BTreeSet<&str> =
                        found.iter().map(|row| row.public_id.as_str()).collect();
                    assert_eq!((found.len(), ids.len()), (count, count), "{sort:?} {limit}");
                }
            }
        }
    }
}

/// Features turned off: their records have no row, a record tied to them
/// says it has no day, and only members who may change every record learn
/// why; a detail its master came back without gets a row.
pub async fn turned_off(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let viewer = service(
        &store,
        caller(tenant, Uuid::now_v7(), &[RECORDS_VIEW_ALL_PERMISSION], &[]),
    );
    let installer = service(
        &store,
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
        .create_object(object("project", "Project"), context())
        .await
        .expect("project");
    admin
        .create_field(TICKET, master("project", "custom:project"), context())
        .await
        .expect("master");
    admin
        .create_object(object("part", "Part"), context())
        .await
        .expect("part");
    for (name, target) in [("project", "custom:project"), ("ticket", OTHER)] {
        admin
            .create_field("custom:part", master(name, target), context())
            .await
            .expect(name);
    }
    let yard = add(&admin, "custom:project", json!({"name": "Yard"})).await;
    let other = add(&admin, OTHER, json!({"name": "Board"})).await;
    add(
        &admin,
        "custom:part",
        json!({"name": "Gate", "custom:project": yard.public_id, "custom:ticket": other.public_id}),
    )
    .await;
    delete(&admin, OTHER, &other.public_id).await;
    assert!(row(&admin, "Gate").await.is_none());
    let roof = add(&admin, "custom:project", json!({"name": "Roof"})).await;
    let lone = add(&admin, "custom:project", json!({"name": "Lone"})).await;
    add(
        &admin,
        TICKET,
        json!({"name": "Slates", "custom:project": roof.public_id}),
    )
    .await;
    delete(&admin, "custom:project", &roof.public_id).await;
    delete(&admin, "custom:project", &lone.public_id).await;
    assert_eq!(row(&admin, "Roof").await.expect("roof").linked, 1);

    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");
    for (who, told) in [(&admin, true), (&viewer, false)] {
        let held = row(who, "Roof").await.expect("roof");
        assert_eq!(held.kept, Kept::FeatureOff { told });
        assert_eq!(held.linked, 0, "nothing of the feature shows");
        assert_eq!(held.can_restore, told);
        // What went with a record of the feature shows, naming nothing.
        let gate = row(who, "Gate").await.expect("gate");
        assert_eq!(gate.kept, Kept::FeatureOff { told });
        assert_eq!(gate.belongs_to, Some(BelongsTo::Unnamed));
        assert!(!gate.can_restore);
        let free = row(who, "Lone").await.expect("lone");
        assert!(matches!(free.kept, Kept::Until(_)));
        let refused = who
            .bin_records(BinRequest {
                object: Some(TICKET.into()),
                ..everything()
            })
            .await
            .expect_err("turned off");
        assert!(matches!(refused, ObjectError::NotFound));
    }
    // Restored meanwhile, the project leaves its ticket behind.
    undelete(&admin, "custom:project", &roof.public_id).await;
    assert_eq!(
        names(&rows(&admin).await),
        ["Gate", "Lone"].map(String::from).into()
    );
    let kinds = admin.bin_types().await.expect("types");
    let kinds: Vec<&str> = kinds.iter().map(|kind| kind.object.as_str()).collect();
    assert_eq!(kinds, ["custom:part", "custom:project"]);
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("on");
    let left = row(&admin, "Slates").await.expect("left behind");
    assert!(left.can_restore && left.belongs_to.is_none());
    assert!(matches!(left.kept, Kept::Until(_)));
    assert!(
        row(&admin, "Gate").await.is_none(),
        "the milestone's row says it"
    );
    assert_eq!(admin.bin_types().await.expect("types").len(), 3);
    undelete(&admin, TICKET, &left.public_id).await;
    assert!(row(&admin, "Slates").await.is_none());
}

/// Records deleted before the deleter was kept, as an upgrade finds them.
pub struct Upgraded {
    pub first: Uuid,
    pub second: Uuid,
    /// Deleted by the first member, restored, and deleted by the second:
    /// one of an object with history, one without.
    pub again: [Record; 2],
    /// The same, for the test to remove the entries of the last deletion.
    pub unknown: [Record; 2],
    /// Deleted by the second member, for the test to delete again while the
    /// upgrade runs.
    pub later: Record,
    /// Deleted and restored.
    pub live: Record,
}

pub async fn before_upgrade(store: &Arc<dyn ObjectStore>, tenant: Uuid) -> Upgraded {
    let [first_id, second_id] = std::array::from_fn(|_| Uuid::now_v7());
    let first = service(store, caller(tenant, first_id, &ADMIN_PERMISSIONS, &[]));
    let second = service(store, caller(tenant, second_id, &ADMIN_PERMISSIONS, &[]));
    for (name, tracked) in [("tracked", true), ("plain", false)] {
        let mut definition = object(name, name);
        definition.track_history = Some(tracked);
        first
            .create_object(definition, context())
            .await
            .expect(name);
    }
    let mut made = Vec::new();
    for object in ["custom:tracked", "custom:plain"] {
        for name in ["again", "unknown"] {
            let record = add(&first, object, json!({"name": name})).await;
            delete(&first, object, &record.public_id).await;
            undelete(&first, object, &record.public_id).await;
            made.push(delete(&second, object, &record.public_id).await);
        }
    }
    let later = add(&first, "custom:plain", json!({"name": "later"})).await;
    let later = delete(&second, "custom:plain", &later.public_id).await;
    let live = add(&first, "custom:plain", json!({"name": "live"})).await;
    delete(&first, "custom:plain", &live.public_id).await;
    let live = undelete(&first, "custom:plain", &live.public_id).await;
    let [again, unknown, plain_again, plain_unknown] = <[Record; 4]>::try_from(made).expect("four");
    Upgraded {
        first: first_id,
        second: second_id,
        again: [again, plain_again],
        unknown: [unknown, plain_unknown],
        later,
        live,
    }
}

pub async fn after_upgrade(store: &Arc<dyn ObjectStore>, tenant: Uuid, before: &Upgraded) {
    let mut tx = store.begin_read(tenant).await.expect("read");
    let mut deleted_by = Vec::new();
    for record in before
        .again
        .iter()
        .chain(&before.unknown)
        .chain([&before.live])
    {
        let record = tx
            .record_by_id(record.id)
            .await
            .expect("read")
            .expect("record");
        deleted_by.push(record.deleted_by);
    }
    // Never the member of an earlier deletion, and nobody when the entry of
    // the last one is gone.
    let second = Some(before.second);
    assert_eq!(deleted_by, [second, second, None, None, None]);
}

/// A detail that went with a record the member cannot see has a row of its
/// own, which names nothing: they could read it, and no other row speaks
/// for it. Members who see that record find the detail counted on its row.
pub async fn hidden_masters(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let viewer = service(
        &store,
        caller(tenant, Uuid::now_v7(), &[RECORDS_VIEW_ALL_PERMISSION], &[]),
    );
    let [role, crew, halls, plans_only, ana_id, cy_id] = std::array::from_fn(|_| Uuid::now_v7());
    let as_ana = |roles: &[Uuid]| service(&store, caller(tenant, ana_id, &[], roles));
    let ana = as_ana(&[role]);
    let cy = service(&store, caller(tenant, cy_id, &[], &[role]));
    for name in ["plan", "venue"] {
        let mut definition = object(name, name);
        definition.sharing_model = Some(SharingModel::Private);
        admin
            .create_object(definition, context())
            .await
            .expect(name);
    }
    admin
        .create_object(object("booking", "booking"), context())
        .await
        .expect("booking");
    for (name, target) in [("plan", "custom:plan"), ("venue", "custom:venue")] {
        admin
            .create_field("custom:booking", master(name, target), context())
            .await
            .expect(name);
    }
    for object in ["custom:plan", "custom:venue", "custom:booking"] {
        for (group, allowed) in [(role, true), (plans_only, object != "custom:venue")] {
            if allowed {
                admin
                    .set_object_permission(object, group, MEMBER, context())
                    .await
                    .expect("members");
            }
        }
    }
    let every = AccessFlags {
        view_all: true,
        ..MEMBER
    };
    admin
        .set_object_permission("custom:venue", halls, every, context())
        .await
        .expect("every hall");

    // Ana's plan decides who reads each booking; the halls are Cy's.
    let plan = add(&ana, "custom:plan", json!({"name": "Boiler cover"})).await;
    let mut venues = Vec::new();
    for (name, shared) in [
        ("private", None),
        ("shared", Some((GranteeKind::User, ana_id))),
        ("crew", Some((GranteeKind::Role, crew))),
    ] {
        let venue = add(&cy, "custom:venue", json!({"name": format!("Hall {name}")})).await;
        if let Some((kind, grantee)) = shared {
            cy.share_record(
                "custom:venue",
                &venue.public_id,
                kind,
                grantee,
                ShareAccess::Read,
                context(),
            )
            .await
            .expect("share");
        }
        add(
            &admin,
            "custom:booking",
            json!({"name": format!("Booking {name}"), "custom:plan": plan.public_id,
                "custom:venue": venue.public_id}),
        )
        .await;
        venues.push(venue);
    }
    for venue in &venues {
        delete(&cy, "custom:venue", &venue.public_id).await;
    }

    let every_hall = ["Hall private", "Hall shared", "Hall crew"];
    let with_crew = as_ana(&[role, crew]);
    let with_halls = as_ana(&[role, halls]);
    let without_halls = as_ana(&[plans_only]);
    for (who, member, seen, own_rows) in [
        ("admin", &admin, &every_hall[..], &[][..]),
        ("viewer", &viewer, &every_hall[..], &[][..]),
        // Cy deleted the bookings with the halls, and may read none.
        ("cy", &cy, &every_hall[..], &[][..]),
        (
            "ana",
            &ana,
            &["Hall shared"][..],
            &["Booking private", "Booking crew"][..],
        ),
        (
            "ana of the crew",
            &with_crew,
            &["Hall shared", "Hall crew"][..],
            &["Booking private"][..],
        ),
        ("ana with every hall", &with_halls, &every_hall[..], &[][..]),
    ] {
        let expected: BTreeSet<String> = seen
            .iter()
            .chain(own_rows)
            .map(ToString::to_string)
            .collect();
        for sort in [BinSort::Latest, BinSort::Oldest, BinSort::Name] {
            let request = BinRequest {
                sort,
                ..BinRequest::default()
            };
            assert_eq!(
                names(&paged(member, &request, 1).await),
                expected,
                "{who} {sort:?}"
            );
        }
        let bookings: BTreeSet<String> = own_rows.iter().map(ToString::to_string).collect();
        let searched = BinRequest {
            search: Some("booking".into()),
            ..everything()
        };
        assert_eq!(names(&paged(member, &searched, 1).await), bookings, "{who}");
        // The type narrows the rows, not what the member sees of the halls.
        let typed = BinRequest {
            object: Some("custom:booking".into()),
            ..everything()
        };
        assert_eq!(names(&paged(member, &typed, 1).await), bookings, "{who}");
        let kinds: BTreeSet<String> = member
            .bin_types()
            .await
            .expect("types")
            .into_iter()
            .map(|kind| kind.object)
            .collect();
        let mut expected = BTreeSet::new();
        if !seen.is_empty() {
            expected.insert("custom:venue".to_owned());
        }
        if !own_rows.is_empty() {
            expected.insert("custom:booking".to_owned());
        }
        assert_eq!(kinds, expected, "{who}");
        for found in rows(member).await {
            if found.object == "custom:booking" {
                assert_eq!(found.belongs_to, Some(BelongsTo::Unnamed), "{who}");
                assert!(!found.can_restore, "{who}");
                assert_eq!(found.linked, 0, "{who}");
            } else {
                assert_eq!(found.linked, i64::from(who != "cy"), "{who}");
            }
        }
    }
    // A member who reads no venues reads no booking, live or in the bin.
    assert!(rows(&without_halls).await.is_empty());
    assert!(without_halls.bin_types().await.expect("types").is_empty());
    let mine = BinRequest {
        deleted_by_me: true,
        ..everything()
    };
    let cys = cy.bin_records(mine).await.expect("cy's").rows;
    assert_eq!(names(&cys), every_hall.map(String::from).into());

    // With the plan in the bin too, ana still finds the booking.
    delete(&ana, "custom:plan", &plan.public_id).await;
    let waits = row(&ana, "Booking private").await.expect("booking");
    assert_eq!(waits.belongs_to, Some(BelongsTo::Unnamed));
    undelete(&ana, "custom:plan", &plan.public_id).await;
    // The hall back, its booking is.
    undelete(&cy, "custom:venue", &venues[0].public_id).await;
    assert!(row(&ana, "Booking private").await.is_none());
}

/// A cursor names a place, not a right: another member's, or one from
/// before the caller lost records, answers what the caller sees now.
pub async fn cursors(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let [role, crew, ana_id] = std::array::from_fn(|_| Uuid::now_v7());
    let ana = service(&store, caller(tenant, ana_id, &[], &[role, crew]));
    let ben = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    let mut definition = object("case", "case");
    definition.sharing_model = Some(SharingModel::Private);
    admin
        .create_object(definition, context())
        .await
        .expect("case");
    admin
        .set_object_permission("custom:case", role, MEMBER, context())
        .await
        .expect("members");
    // By name and by time alike: ana's, ben's shared with the crew, ben's.
    for number in 0..4 {
        for (who, kind) in [(&ana, "a"), (&ben, "crew"), (&ben, "z")] {
            let name = format!("{number} {kind}");
            let case = add(who, "custom:case", json!({"name": name})).await;
            if kind == "crew" {
                who.share_record(
                    "custom:case",
                    &case.public_id,
                    GranteeKind::Role,
                    crew,
                    ShareAccess::Read,
                    context(),
                )
                .await
                .expect("share");
            }
            delete(who, "custom:case", &case.public_id).await;
        }
    }
    // Ana after she left the crew.
    let left = service(&store, caller(tenant, ana_id, &[], &[role]));
    for sort in [BinSort::Oldest, BinSort::Name] {
        for search in [None, Some(" ".to_owned() + "z")] {
            let first = BinRequest {
                sort,
                limit: Some(2),
                ..BinRequest::default()
            };
            // The page ends at "0 crew", which only ana and ben see.
            let page = ana.bin_records(first.clone()).await.expect("page");
            assert_eq!(page.rows[1].name, "0 crew");
            let next = |search: &Option<String>| BinRequest {
                cursor: page.next_cursor.clone(),
                search: search.clone(),
                sort,
                ..everything()
            };
            let found = |rows: Vec<BinRow>| rows.into_iter().map(|row| row.name);
            let on = left.bin_records(next(&None)).await.expect("left the crew");
            assert_eq!(
                found(on.rows).collect::<Vec<_>>(),
                ["1 a", "2 a", "3 a"],
                "{sort:?}"
            );
            assert_eq!(on.next_cursor, None);
            let on = ben.bin_records(next(&None)).await.expect("ben");
            assert_eq!(
                found(on.rows).collect::<Vec<_>>(),
                ["0 z", "1 crew", "1 z", "2 crew", "2 z", "3 crew", "3 z"],
                "{sort:?}"
            );
            let on = left.bin_records(next(&search)).await.expect("search");
            let expected: &[&str] = match search {
                None => &["1 a", "2 a", "3 a"],
                Some(_) => &[],
            };
            assert_eq!(found(on.rows).collect::<Vec<_>>(), expected, "{sort:?}");
            assert_eq!(on.next_cursor, None);
        }
    }
    // Without the object at all, it is an empty bin like any other.
    let nobody = service(&store, caller(tenant, ana_id, &[], &[]));
    let page = ana
        .bin_records(BinRequest {
            limit: Some(1),
            ..BinRequest::default()
        })
        .await
        .expect("page");
    let on = nobody
        .bin_records(BinRequest {
            cursor: page.next_cursor,
            ..everything()
        })
        .await
        .expect("no access");
    assert!(on.rows.is_empty() && on.next_cursor.is_none());
}
