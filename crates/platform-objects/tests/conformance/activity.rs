//! Record activity on every backend (ADR 0017, "Record activity"): every
//! write leaves one entry with the version it left the record at, whether
//! or not the object or its fields track history, including a roll-up's
//! update of its master. Activity follows record visibility, pages newest
//! version first, and imports bring it with their history.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use chrono::{DateTime, Duration, Utc};
use platform_id::PublicId;
use platform_objects::import::{ImportedHistory, ImportedRecord};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

async fn activity(service: &ObjectService, object: &str, public_id: &str) -> Vec<RecordActivity> {
    service
        .record_activity(object, public_id, None, None)
        .await
        .expect("activity")
        .entries
}

fn versions(entries: &[RecordActivity]) -> Vec<(ActivityKind, i64)> {
    entries
        .iter()
        .map(|entry| (entry.kind, entry.version))
        .collect()
}

fn imported_entry(kind: HistoryKind, at: DateTime<Utc>, version: Option<i64>) -> ImportedHistory {
    ImportedHistory {
        id: Some(Uuid::now_v7()),
        kind,
        field: None,
        old_value: None,
        new_value: None,
        changed_at: at,
        changed_by: None,
        version,
    }
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let member = Uuid::now_v7();
    let admin = service(&store, caller(tenant, member, &ADMIN_PERMISSIONS, &[]));
    let web = || context().with_source(MutationSource::web());

    // An object that tracks no history at all.
    admin
        .create_object(object("visit", "Visit"), context())
        .await
        .expect("visit");
    admin
        .create_field("custom:visit", field("note", FieldType::Text), context())
        .await
        .expect("note");

    // --- Every write, one entry, with its version -------------------------
    let created = admin
        .create_record(
            "custom:visit",
            &body(json!({"name": "Visit", "custom:note": "first"})),
            web(),
        )
        .await
        .expect("create");
    let updated = admin
        .update_record(
            "custom:visit",
            &created.public_id,
            created.version,
            &body(json!({"custom:note": "second"})),
            web(),
        )
        .await
        .expect("update an untracked field");
    let archived = admin
        .archive_record("custom:visit", &created.public_id, updated.version, web())
        .await
        .expect("archive");
    let unarchived = admin
        .unarchive_record("custom:visit", &created.public_id, archived.version, web())
        .await
        .expect("unarchive");
    let deleted = admin
        .delete_record(
            "custom:visit",
            &created.public_id,
            unarchived.version,
            web(),
        )
        .await
        .expect("delete");
    let restored = admin
        .undelete_record("custom:visit", &created.public_id, deleted.version, web())
        .await
        .expect("undelete");
    assert_eq!(restored.version, 6);
    let entries = activity(&admin, "custom:visit", &created.public_id).await;
    assert_eq!(
        versions(&entries),
        vec![
            (ActivityKind::Undeleted, 6),
            (ActivityKind::Deleted, 5),
            (ActivityKind::Unarchived, 4),
            (ActivityKind::Archived, 3),
            (ActivityKind::Updated, 2),
            (ActivityKind::Created, 1),
        ],
        "newest version first, one entry per write"
    );
    assert!(entries.iter().all(|entry| {
        entry.changed_by == Some(member)
            && entry.source.map(|source| source.kind) == Some(SourceKind::Web)
            && entry.record_id == created.id
    }));
    // Stores keep microseconds.
    assert_eq!(
        entries[0].changed_at.timestamp_micros(),
        restored.updated_at.timestamp_micros()
    );
    let (history, _) = admin
        .record_history("custom:visit", &created.public_id, None, None)
        .await
        .expect("history");
    assert!(
        history.entries.is_empty(),
        "the object tracks no history; activity is kept all the same"
    );
    // What changed that no history tells is kept beside the entry, by name
    // (ADR 0055 §8), and never answered with it.
    let mut tx = store.begin_read(tenant).await.expect("read");
    for (after, fields) in [(1, vec!["custom:note".to_owned()]), (2, Vec::new())] {
        let told = tx.unrecorded_after(created.id, after).await.expect("told");
        assert_eq!(told, Some(fields.into_iter().collect()), "after {after}");
    }
    drop(tx);

    // --- Paging -------------------------------------------------------------
    let first = admin
        .record_activity("custom:visit", &created.public_id, None, Some(4))
        .await
        .expect("first page");
    assert_eq!(first.entries.len(), 4);
    let cursor = first.next_cursor.expect("more to come");
    let rest = admin
        .record_activity("custom:visit", &created.public_id, Some(&cursor), Some(4))
        .await
        .expect("second page");
    assert_eq!(
        versions(&rest.entries),
        vec![(ActivityKind::Updated, 2), (ActivityKind::Created, 1)]
    );
    assert_eq!(rest.next_cursor, None);
    for limit in [0, 201] {
        assert!(matches!(
            admin
                .record_activity("custom:visit", &created.public_id, None, Some(limit))
                .await,
            Err(ObjectError::Validation(_))
        ));
    }
    assert!(matches!(
        admin
            .record_activity(
                "custom:visit",
                &created.public_id,
                Some("not-a-cursor"),
                None
            )
            .await,
        Err(ObjectError::Validation(_))
    ));

    // --- Visibility ---------------------------------------------------------
    let stranger = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));
    assert!(matches!(
        stranger
            .record_activity("custom:visit", &created.public_id, None, None)
            .await,
        Err(ObjectError::NotFound)
    ));
    // In the recycle bin, activity stays readable.
    let binned = admin
        .delete_record("custom:visit", &created.public_id, restored.version, web())
        .await
        .expect("bin it");
    assert_eq!(
        activity(&admin, "custom:visit", &created.public_id).await[0].version,
        binned.version
    );

    // --- A roll-up's update of its master is a write --------------------------
    for (name, label) in [("account", "Account"), ("line", "Line")] {
        admin
            .create_object(object(name, label), context())
            .await
            .expect("object");
    }
    let mut parent = field("account", FieldType::MasterDetail);
    parent.reference_object = Some("custom:account".into());
    admin
        .create_field("custom:line", parent, context())
        .await
        .expect("master-detail");
    let mut lines = field("lines", FieldType::Rollup);
    lines.rollup = Some(CreateRollup {
        function: RollupFunction::Count,
        object: "custom:line".into(),
        relationship: "custom:account".into(),
        field: None,
    });
    admin
        .create_field("custom:account", lines, context())
        .await
        .expect("roll-up");
    let account = admin
        .create_record("custom:account", &body(json!({"name": "Acme"})), web())
        .await
        .expect("account");
    admin
        .create_record(
            "custom:line",
            &body(json!({"name": "Line", "custom:account": account.public_id})),
            web(),
        )
        .await
        .expect("line");
    let recounted = admin
        .get_record("custom:account", &account.public_id, false)
        .await
        .expect("account again");
    assert_eq!(recounted.values.get("custom:lines"), Some(&json!(1)));
    assert!(recounted.version > account.version, "the count moved it");
    // No history tells of a roll-up (ADR 0055 §8).
    let mut tx = store.begin_read(tenant).await.expect("read");
    let told = tx.unrecorded_after(account.id, account.version).await;
    assert_eq!(
        told.expect("told"),
        Some(["custom:lines".to_owned()].into())
    );
    drop(tx);
    let entries = activity(&admin, "custom:account", &account.public_id).await;
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.version)
            .collect::<Vec<_>>(),
        (1..=recounted.version).rev().collect::<Vec<_>>(),
        "every version the master took has its entry"
    );
    assert_eq!(
        entries.last().map(|entry| entry.kind),
        Some(ActivityKind::Created)
    );
    assert!(entries[..entries.len() - 1]
        .iter()
        .all(|entry| entry.kind == ActivityKind::Updated));

    // --- Imports bring their versions ----------------------------------------
    let migrator = service(&store, ObjectCaller::migrator(tenant, member));
    let (visit, _) = admin.describe("custom:visit").await.expect("visit");
    let earlier =
        DateTime::from_timestamp_micros((Utc::now() - Duration::days(90)).timestamp_micros())
            .expect("a time");
    let imported = |sequence: u64, history: Vec<ImportedHistory>| ImportedRecord {
        id: Uuid::now_v7(),
        public_id: PublicId::new(&visit.key_prefix, sequence)
            .expect("id")
            .as_str()
            .to_owned(),
        values: body(json!({"name": "Imported"})),
        owner_id: None,
        version: 3,
        created_at: earlier,
        created_by: None,
        updated_at: earlier + Duration::days(2),
        updated_by: None,
        archived_at: None,
        deleted_at: None,
        history,
    };
    let made = imported_entry(HistoryKind::Created, earlier, Some(1));
    let changed = imported_entry(HistoryKind::Updated, earlier + Duration::days(1), Some(2));
    // A field's entry is history only, version or not.
    let mut field_entry =
        imported_entry(HistoryKind::Changed, earlier + Duration::days(2), Some(3));
    field_entry.field = Some("custom:note".into());
    field_entry.new_value = Some(json!("typed"));
    // An entry without a version is history only.
    let unversioned = imported_entry(HistoryKind::Archived, earlier + Duration::days(2), None);
    let record = imported(
        500,
        vec![made.clone(), changed.clone(), field_entry, unversioned],
    );
    migrator
        .import_records("custom:visit", vec![record.clone()], 500, context())
        .await
        .expect("import");
    let entries = activity(&admin, "custom:visit", &record.public_id).await;
    assert_eq!(
        entries
            .iter()
            .map(|entry| (entry.id, entry.kind, entry.version, entry.changed_at))
            .collect::<Vec<_>>(),
        vec![
            (
                changed.id.expect("id"),
                ActivityKind::Updated,
                2,
                changed.changed_at
            ),
            (
                made.id.expect("id"),
                ActivityKind::Created,
                1,
                made.changed_at
            ),
        ],
        "versioned entries without a field, under their history ids"
    );
    assert!(entries
        .iter()
        .all(|entry| { entry.source.map(|source| source.kind) == Some(SourceKind::System) }));
    // Nobody knows what those left out of history.
    let mut tx = store.begin_read(tenant).await.expect("read");
    let told = tx.unrecorded_after(record.id, 0).await.expect("told");
    assert_eq!(told, None);
    drop(tx);
    // A version the record never had is refused.
    for version in [0, 4] {
        let refused = migrator
            .import_records(
                "custom:visit",
                vec![imported(
                    501,
                    vec![imported_entry(HistoryKind::Created, earlier, Some(version))],
                )],
                501,
                context(),
            )
            .await
            .expect_err("version out of range");
        match refused {
            ObjectError::Validation(issues) => assert!(issues.iter().any(|issue| {
                issue.code == "records.import_version_invalid"
                    && issue.field.ends_with("history/0/version")
            })),
            other => panic!("expected a validation error, got {other:?}"),
        }
    }
}
