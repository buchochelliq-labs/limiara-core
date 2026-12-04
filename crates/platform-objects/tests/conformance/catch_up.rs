//! A migration's catch-up on every backend (ADR 0035 §2, slice 3): the
//! migrator replaces records it imported earlier with how they are now at
//! the source, removes the ones the source purged, and reads them back to
//! verify. Only the migrator may do any of it; a replacement must name a
//! record of the object with its public id, keeps unique values unique, and
//! is logged by what it changed; a removal refuses records still pointed
//! to from outside it and tells replicas as a purge does.

use super::{caller, context, field, object, service, ADMIN_PERMISSIONS};
use chrono::{DateTime, Duration, Utc};
use platform_id::PublicId;
use platform_objects::import::{
    ImportedHistory, ImportedRecord, IMPORT_MISSING, IMPORT_REFERENCED,
};
use platform_objects::*;
use serde_json::{json, Map, Value};
use std::sync::Arc;
use uuid::Uuid;

const ORG: &str = "custom:org";
const PERSON: &str = "custom:person";

fn record(prefix: &str, sequence: u64, values: Value, at: DateTime<Utc>) -> ImportedRecord {
    ImportedRecord {
        id: Uuid::now_v7(),
        public_id: PublicId::new(prefix, sequence)
            .expect("id")
            .as_str()
            .to_owned(),
        values: values.as_object().cloned().unwrap_or_else(Map::new),
        owner_id: None,
        version: 1,
        created_at: at,
        created_by: None,
        updated_at: at,
        updated_by: None,
        archived_at: None,
        deleted_at: None,
        history: Vec::new(),
    }
}

fn last_kind(page: &ChangePage, public_id: &str) -> Option<ChangeKind> {
    page.changes
        .iter()
        .rev()
        .find(|(_, change)| change.public_id == public_id)
        .map(|(_, change)| change.kind)
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let member = Uuid::now_v7();
    let admin = service(&store, caller(tenant, member, &ADMIN_PERMISSIONS, &[]));
    let migrator = service(&store, ObjectCaller::migrator(tenant, member));
    for (name, label) in [("org", "Org"), ("person", "Person")] {
        admin
            .create_object(object(name, label), context())
            .await
            .expect("object");
    }
    let (org, _) = admin.describe(ORG).await.expect("org");
    let (person, _) = admin.describe(PERSON).await.expect("person");
    let mut employer = field("employer", FieldType::Lookup);
    employer.reference_object = Some(ORG.into());
    let mut email = field("email", FieldType::Email);
    email.unique = true;
    for definition in [employer, email] {
        admin
            .create_field(PERSON, definition, context())
            .await
            .expect("field");
    }
    let earlier =
        DateTime::from_timestamp_micros((Utc::now() - Duration::days(90)).timestamp_micros())
            .expect("a time");
    let acme = record(&org.key_prefix, 1, json!({"name": "Acme"}), earlier);
    let globex = record(&org.key_prefix, 2, json!({"name": "Globex"}), earlier);
    let gone = record(&org.key_prefix, 3, json!({"name": "Gone"}), earlier);
    migrator
        .import_records(
            ORG,
            vec![acme.clone(), globex.clone(), gone.clone()],
            3,
            context(),
        )
        .await
        .expect("organisations");
    let ada = record(
        &person.key_prefix,
        1,
        json!({"name": "Ada", "custom:employer": acme.public_id, "custom:email": "ada@example.com"}),
        earlier,
    );
    let bea = record(
        &person.key_prefix,
        2,
        json!({"name": "Bea", "custom:employer": gone.public_id, "custom:email": "bea@example.com"}),
        earlier,
    );
    migrator
        .import_records(PERSON, vec![ada.clone(), bea.clone()], 2, context())
        .await
        .expect("people");
    let before = admin
        .list_changes(None, Some(200), None)
        .await
        .expect("changes");

    // --- Only the migrator replaces, removes or reads back ----------------
    for refused in [admin.clone(), service(&store, ObjectCaller::system(tenant))] {
        assert!(matches!(
            refused
                .replace_imported_records(ORG, vec![acme.clone()], 0, context())
                .await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused
                .remove_imported_records(ORG, &[gone.id], context())
                .await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused.imported_record_ids(ORG).await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused.imported_records(&[acme.id]).await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused.imported_object(ORG).await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused.imported_record_sequence(ORG).await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused.imported_history_ids(&[acme.id]).await,
            Err(ObjectError::PermissionDenied)
        ));
    }

    // --- Replacing takes the source's state as it is now ------------------
    let later = earlier + Duration::days(10);
    let mut renamed = acme.clone();
    renamed.values = json!({"name": "Acme Ltd"})
        .as_object()
        .cloned()
        .expect("values");
    renamed.version = 4;
    renamed.updated_at = later;
    renamed.archived_at = Some(later);
    let entry_id = Uuid::now_v7();
    renamed.history = vec![ImportedHistory {
        id: Some(entry_id),
        kind: HistoryKind::Changed,
        field: Some("name".into()),
        old_value: Some(json!("Acme")),
        new_value: Some(json!("Acme Ltd")),
        changed_at: later,
        changed_by: None,
        version: None,
    }];
    let mut binned = globex.clone();
    binned.version = 2;
    binned.updated_at = later;
    binned.deleted_at = Some(later);
    let report = migrator
        .replace_imported_records(ORG, vec![renamed.clone(), binned.clone()], 3, context())
        .await
        .expect("replace organisations");
    assert_eq!(report.imported, 2);
    let read = admin
        .get_record(ORG, &acme.public_id, false)
        .await
        .expect("acme");
    assert_eq!(read.name, "Acme Ltd");
    assert_eq!(read.version, 4);
    assert_eq!(read.updated_at, later);
    assert_eq!(read.archived_at, Some(later));
    let (history, _) = admin
        .record_history(ORG, &acme.public_id, None, None)
        .await
        .expect("history");
    assert_eq!(history.entries.len(), 1, "only the entry the source added");
    assert!(admin
        .get_record(ORG, &globex.public_id, false)
        .await
        .is_err());
    let changes = admin
        .list_changes(Some(before.head), Some(200), None)
        .await
        .expect("changes");
    assert_eq!(
        last_kind(&changes, &acme.public_id),
        Some(ChangeKind::Updated)
    );
    assert_eq!(
        last_kind(&changes, &globex.public_id),
        Some(ChangeKind::Deleted)
    );
    // Back out of the recycle bin at the source: undeleted here.
    let mut restored = binned.clone();
    restored.version = 3;
    restored.deleted_at = None;
    migrator
        .replace_imported_records(ORG, vec![restored], 3, context())
        .await
        .expect("restore");
    let changes = admin
        .list_changes(Some(before.head), Some(200), None)
        .await
        .expect("changes");
    assert_eq!(
        last_kind(&changes, &globex.public_id),
        Some(ChangeKind::Undeleted)
    );

    // --- A replacement names a record of the object, as it is known ------
    let stranger = record(&org.key_prefix, 9, json!({"name": "Stranger"}), earlier);
    let mut moved = acme.clone();
    moved.public_id = PublicId::new(&org.key_prefix, 8)
        .expect("id")
        .as_str()
        .to_owned();
    for wrong in [stranger, moved] {
        assert!(matches!(
            migrator
                .replace_imported_records(ORG, vec![wrong], 3, context())
                .await,
            Err(ObjectError::Conflict(code)) if code == IMPORT_MISSING
        ));
    }
    // Not through another object, even under one of its public ids.
    let mut elsewhere = renamed.clone();
    elsewhere.public_id = ada.public_id.clone();
    assert!(matches!(
        migrator
            .replace_imported_records(PERSON, vec![elsewhere], 3, context())
            .await,
        Err(ObjectError::Conflict(code)) if code == IMPORT_MISSING
    ));

    // --- Unique values stay unique, and a batch is all or nothing ---------
    let mut ada_moved = ada.clone();
    ada_moved.version = 2;
    ada_moved.values = json!({"name": "Ada", "custom:email": "ada@new.example.com"})
        .as_object()
        .cloned()
        .expect("values");
    let mut bea_clash = bea.clone();
    bea_clash.version = 2;
    bea_clash.values =
        json!({"name": "Bea", "custom:employer": gone.public_id, "custom:email": "ada@new.example.com"})
            .as_object()
            .cloned()
            .expect("values");
    assert!(migrator
        .replace_imported_records(PERSON, vec![ada_moved.clone(), bea_clash], 2, context())
        .await
        .is_err());
    let read = admin
        .get_record(PERSON, &ada.public_id, false)
        .await
        .expect("ada");
    assert_eq!(read.version, 1, "the batch left nothing behind");
    // Ada's old email is free once she gives it up.
    let mut bea_takes = bea.clone();
    bea_takes.version = 2;
    bea_takes.values =
        json!({"name": "Bea", "custom:employer": gone.public_id, "custom:email": "ada@example.com"})
            .as_object()
            .cloned()
            .expect("values");
    migrator
        .replace_imported_records(PERSON, vec![ada_moved, bea_takes], 2, context())
        .await
        .expect("swap emails");
    let read = admin
        .get_record(PERSON, &bea.public_id, false)
        .await
        .expect("bea");
    assert_eq!(
        read.values.get("custom:email"),
        Some(&json!("ada@example.com"))
    );

    // --- Removing what the source purged ---------------------------------
    // Bea still points at the purged organisation: refused until the
    // catch-up replaces her with the source's cleared value.
    assert!(matches!(
        migrator
            .remove_imported_records(ORG, &[gone.id], context())
            .await,
        Err(ObjectError::Conflict(code)) if code == IMPORT_REFERENCED
    ));
    assert!(matches!(
        migrator
            .remove_imported_records(ORG, &[ada.id], context())
            .await,
        Err(ObjectError::Conflict(code)) if code == IMPORT_MISSING
    ));
    let mut bea_cleared = bea.clone();
    bea_cleared.version = 3;
    bea_cleared.values = json!({"name": "Bea", "custom:email": "ada@example.com"})
        .as_object()
        .cloned()
        .expect("values");
    migrator
        .replace_imported_records(PERSON, vec![bea_cleared], 2, context())
        .await
        .expect("clear the lookup");
    let purges = admin
        .list_changes(None, Some(1), None)
        .await
        .expect("changes")
        .purges;
    // Removed whatever its state: this one was never deleted here.
    assert_eq!(
        migrator
            .remove_imported_records(ORG, &[gone.id], context())
            .await
            .expect("remove"),
        1
    );
    assert!(admin.get_record(ORG, &gone.public_id, true).await.is_err());
    assert_eq!(
        admin
            .list_changes(None, Some(1), None)
            .await
            .expect("changes")
            .purges,
        purges + 1,
        "replicas learn of it as of a purge"
    );

    // --- Reading back to verify ------------------------------------------
    let ids = migrator.imported_record_ids(ORG).await.expect("ids");
    let mut expected = vec![acme.id, globex.id];
    expected.sort_unstable();
    assert_eq!(ids, expected, "every state, in id order, purged ones gone");
    let records = migrator
        .imported_records(&[acme.id, gone.id, globex.id])
        .await
        .expect("records");
    let names: Vec<&str> = records.iter().map(|record| record.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["Acme Ltd", "Globex"],
        "ids that are not records left out"
    );
    let entries = migrator
        .imported_history_ids(&[acme.id, gone.id, globex.id])
        .await
        .expect("history ids");
    assert_eq!(
        entries,
        std::collections::BTreeMap::from([
            (acme.id, std::collections::BTreeSet::from([entry_id])),
            (globex.id, std::collections::BTreeSet::new())
        ]),
        "the entry the replacement added, under the source's id; ids that are not records left out"
    );
    let read = migrator.imported_object(PERSON).await.expect("definition");
    assert!(read
        .fields
        .iter()
        .any(|field| field.api_name == "custom:email"));

    // --- Definitions brought in line with the source ----------------------
    let badge_id = Uuid::now_v7();
    let mut badge = field("badge", FieldType::Text);
    badge.max_length = Some(10);
    migrator
        .import_field(PERSON, badge_id, badge.clone(), context())
        .await
        .expect("badge");
    let carrying = |sequence: u64, value: &str| {
        record(
            &person.key_prefix,
            sequence,
            json!({"name": format!("Holder {sequence}"), "custom:badge": value}),
            earlier,
        )
    };
    let first = carrying(40, "B1");
    let second = carrying(41, "B1");
    migrator
        .import_records(PERSON, vec![first.clone(), second.clone()], 41, context())
        .await
        .expect("badge holders");
    for refused in [admin.clone(), service(&store, ObjectCaller::system(tenant))] {
        assert!(matches!(
            refused
                .reconcile_imported_field(PERSON, badge_id, badge.clone(), context())
                .await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused
                .remove_imported_validation_rule(PERSON, "badge_min_length", context())
                .await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            refused.imported_validation_rules(PERSON).await,
            Err(ObjectError::PermissionDenied)
        ));
    }
    // Nothing differs: nothing changes.
    let same = migrator
        .reconcile_imported_field(PERSON, badge_id, badge.clone(), context())
        .await
        .expect("same");
    let version = same.version;
    // A new label, and the declared limit taken away.
    let mut desired = badge.clone();
    desired.label = "Badge number".into();
    desired.max_length = None;
    let changed = migrator
        .reconcile_imported_field(PERSON, badge_id, desired.clone(), context())
        .await
        .expect("relabelled");
    assert_eq!(changed.label, "Badge number");
    assert_eq!(changed.max_length, Some(255), "back to text's default");
    assert!(changed.version > version);
    // Unique only once the values are.
    desired.unique = true;
    assert!(matches!(
        migrator
            .reconcile_imported_field(PERSON, badge_id, desired.clone(), context())
            .await,
        Err(ObjectError::Conflict(code)) if code == "records.duplicate_value"
    ));
    let read = migrator.imported_object(PERSON).await.expect("person");
    let held = read
        .fields
        .iter()
        .find(|field| field.id == badge_id)
        .expect("badge");
    assert!(!held.unique, "nothing changed");
    assert_eq!(held.label, "Badge number");
    let mut renumbered = second.clone();
    renumbered.version = 2;
    renumbered.values = json!({"name": "Holder 41", "custom:badge": "B2"})
        .as_object()
        .cloned()
        .expect("values");
    migrator
        .replace_imported_records(PERSON, vec![renumbered], 41, context())
        .await
        .expect("renumbered");
    let unique = migrator
        .reconcile_imported_field(PERSON, badge_id, desired.clone(), context())
        .await
        .expect("unique");
    assert!(unique.unique && unique.indexed);
    let mut clash = carrying(42, "B1");
    clash.id = Uuid::now_v7();
    assert!(
        migrator
            .import_records(PERSON, vec![clash], 42, context())
            .await
            .is_err(),
        "the engine now keeps the badge unique"
    );
    assert_eq!(
        migrator
            .reconcile_imported_field(PERSON, badge_id, desired.clone(), context())
            .await
            .expect("again")
            .version,
        unique.version,
        "reconciled once"
    );
    // No longer unique, nor indexed: the index uniqueness kept goes too.
    let mut loose = desired.clone();
    loose.unique = false;
    loose.indexed = false;
    let loosened = migrator
        .reconcile_imported_field(PERSON, badge_id, loose.clone(), context())
        .await
        .expect("loosened");
    assert!(!loosened.unique);
    assert!(!loosened.indexed, "the index uniqueness kept goes too");
    // A read permission is brought in line too, and taken away again.
    let mut guarded = loose.clone();
    guarded.read_permission = Some("example.badges.read".into());
    let read_guarded = migrator
        .reconcile_imported_field(PERSON, badge_id, guarded.clone(), context())
        .await
        .expect("read permission");
    assert_eq!(
        read_guarded.read_permission.as_deref(),
        Some("example.badges.read")
    );
    assert_eq!(
        migrator
            .reconcile_imported_field(PERSON, badge_id, guarded, context())
            .await
            .expect("again")
            .version,
        read_guarded.version,
        "reconciled once"
    );
    let open = migrator
        .reconcile_imported_field(PERSON, badge_id, loose.clone(), context())
        .await
        .expect("read permission removed");
    assert_eq!(open.read_permission, None);
    // A plugin's own field is not the migration's to change.
    assert!(matches!(
        migrator
            .reconcile_imported_field(PERSON, Uuid::now_v7(), desired, context())
            .await,
        Err(ObjectError::NotFound)
    ));

    // --- Rules brought in line with the source ----------------------------
    let rule = |condition: &str| {
        serde_json::from_value::<CreateValidationRule>(json!({
            "name": "badge_min_length",
            "condition": condition,
            "message": "Badge number has at least 2 characters.",
            "error_field": "custom:badge",
        }))
        .expect("rule")
    };
    let created = migrator
        .reconcile_imported_validation_rule(
            PERSON,
            rule("AND(NOT(ISBLANK(custom:badge)), LEN(custom:badge) < 2)"),
            context(),
        )
        .await
        .expect("added");
    let updated = migrator
        .reconcile_imported_validation_rule(
            PERSON,
            rule("AND(NOT(ISBLANK(custom:badge)), LEN(custom:badge) < 3)"),
            context(),
        )
        .await
        .expect("updated");
    assert_eq!(updated.id, created.id);
    assert_eq!(updated.version, created.version + 1);
    assert!(updated.condition.contains("< 3"));
    let again = migrator
        .reconcile_imported_validation_rule(
            PERSON,
            rule("AND(NOT(ISBLANK(custom:badge)), LEN(custom:badge) < 3)"),
            context(),
        )
        .await
        .expect("same");
    assert_eq!(again.version, updated.version, "nothing differs");
    assert!(migrator
        .imported_validation_rules(PERSON)
        .await
        .expect("rules")
        .iter()
        .any(|rule| rule.name == "badge_min_length"));
    assert!(migrator
        .remove_imported_validation_rule(PERSON, "badge_min_length", context())
        .await
        .expect("removed"));
    assert!(!migrator
        .remove_imported_validation_rule(PERSON, "badge_min_length", context())
        .await
        .expect("already gone"));
}
