//! The standard Notes field on every backend (ADR 0051 §4): long text kept
//! on the record, written through the ordinary save with its version,
//! history, change log and search, selected but never filtered by the
//! query language, and an object setting that turns it off. Turned off,
//! notes are hidden everywhere and refused as an unknown field, and what
//! records hold comes back when they are turned on again. On a device, the
//! replica keeps notes only while they are on, and merges them like the
//! name.

use super::push::{flush, remote};
use super::{body, caller, context, object, service, ADMIN_PERMISSIONS};
use platform_objects::replica_definitions::RemoteObject;
use platform_objects::service::ListRecords;
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const JOB: &str = "custom:job";

fn switch(version: i64, enabled: bool) -> UpdateObject {
    UpdateObject {
        notes_enabled: Some(enabled),
        path_field: None,
        name_from: None,
        name_auto: None,
        calendar_start: None,
        calendar_end: None,
        expected_version: version,
        label: None,
        plural_label: None,
        description: None,
        name_label: None,
        sharing_model: None,
        grant_hierarchy: None,
        track_history: None,
        searchable: None,
        in_navigation: None,
    }
}

fn issues(error: ObjectError) -> Vec<(String, &'static str)> {
    match error {
        ObjectError::Validation(issues) => issues
            .into_iter()
            .map(|issue| (issue.field, issue.code))
            .collect(),
        other => panic!("expected a validation error, got {other:?}"),
    }
}

fn request(q: &str) -> QueryRequest {
    QueryRequest {
        q: q.to_owned(),
        ..QueryRequest::default()
    }
}

async fn found(service: &ObjectService, q: &str) -> Vec<String> {
    service
        .search(SearchRequest {
            q: q.to_owned(),
            object: Some(JOB.into()),
            limit: None,
        })
        .await
        .expect("search")
        .into_iter()
        .flat_map(|group| group.records.into_iter().map(|hit| hit.public_id))
        .collect()
}

async fn note_history(service: &ObjectService, id: &str) -> Vec<(Option<Value>, Option<Value>)> {
    service
        .record_history(JOB, id, None, None)
        .await
        .expect("history")
        .0
        .entries
        .into_iter()
        .filter(|entry| entry.field.as_deref() == Some("notes"))
        .map(|entry| (entry.old_value, entry.new_value))
        .collect()
}

async fn turn(service: &ObjectService, enabled: bool) -> ObjectDefinition {
    let (job, _) = service.describe(JOB).await.expect("describe");
    service
        .update_object(JOB, switch(job.version, enabled), context())
        .await
        .expect("notes switched")
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let mut job = object("job", "Job");
    job.track_history = Some(true);
    let job = admin.create_object(job, context()).await.expect("job");
    assert!(job.notes_enabled, "notes are on by default");
    let mut quiet = object("quiet", "Quiet");
    quiet.notes_enabled = Some(false);
    let quiet = admin.create_object(quiet, context()).await.expect("quiet");
    assert!(!quiet.notes_enabled, "an object may start without notes");

    // --- Writing notes -----------------------------------------------------
    let boiler = admin
        .create_record(
            JOB,
            &body(json!({"name": "Boiler", "notes": "  Pressure is low.\n\tCheck the valve.  "})),
            context(),
        )
        .await
        .expect("a job with notes");
    assert_eq!(
        boiler.notes.as_deref(),
        Some("Pressure is low.\n\tCheck the valve."),
        "trimmed like long text, line breaks and tabs kept"
    );
    let blank = admin
        .create_record(
            JOB,
            &body(json!({"name": "Blank", "notes": "   "})),
            context(),
        )
        .await
        .expect("blank notes");
    assert_eq!(blank.notes, None, "blank notes are none");

    let longest = "n".repeat(32_768);
    let full = admin
        .update_record(
            JOB,
            &blank.public_id,
            blank.version,
            &body(json!({"notes": longest})),
            context(),
        )
        .await
        .expect("notes at the long-text limit");
    assert_eq!(full.notes.as_deref().map(str::len), Some(32_768));
    for (value, code) in [
        (json!("n".repeat(32_769)), "records.value_too_long"),
        (json!(42), "records.value_type"),
        (json!("bell \u{7}"), "records.value_invalid"),
    ] {
        let refused = admin
            .update_record(
                JOB,
                &full.public_id,
                full.version,
                &body(json!({ "notes": value })),
                context(),
            )
            .await
            .expect_err("refused notes");
        assert_eq!(issues(refused), vec![("notes".to_owned(), code)]);
    }
    let cleared = admin
        .update_record(
            JOB,
            &full.public_id,
            full.version,
            &body(json!({"notes": null})),
            context(),
        )
        .await
        .expect("cleared");
    assert_eq!(cleared.notes, None);

    // The record's version guards notes as any other change.
    let stale = admin
        .update_record(
            JOB,
            &boiler.public_id,
            boiler.version - 1,
            &body(json!({"notes": "late"})),
            context(),
        )
        .await;
    assert!(matches!(stale, Err(ObjectError::VersionConflict)));
    let boiler = admin
        .update_record(
            JOB,
            &boiler.public_id,
            boiler.version,
            &body(json!({"notes": "Pressure is low.\nValve replaced."})),
            context(),
        )
        .await
        .expect("notes changed");
    assert_eq!(
        admin
            .get_record(JOB, &boiler.public_id, false)
            .await
            .expect("read")
            .notes
            .as_deref(),
        Some("Pressure is low.\nValve replaced.")
    );

    // The change log and events name the field, never its text.
    let log = admin
        .list_changes(None, Some(200), Some(JOB))
        .await
        .expect("changes");
    let boiler_changes: Vec<&RecordChange> = log
        .changes
        .iter()
        .map(|(_, change)| change)
        .filter(|change| change.public_id == boiler.public_id)
        .collect();
    assert_eq!(
        boiler_changes.first().map(|change| change.fields.clone()),
        Some(vec!["name".to_owned(), "notes".to_owned()])
    );
    assert_eq!(
        boiler_changes.last().map(|change| change.fields.clone()),
        Some(vec!["notes".to_owned()])
    );
    assert!(!format!("{:?}", log.changes).contains("Valve"));

    // History keeps notes like the name.
    assert_eq!(
        note_history(&admin, &boiler.public_id).await,
        vec![(
            Some(json!("Pressure is low.\n\tCheck the valve.")),
            Some(json!("Pressure is low.\nValve replaced.")),
        )]
    );

    // Search finds words in notes.
    assert_eq!(found(&admin, "valve").await, vec![boiler.public_id.clone()]);

    // The query language selects notes and never filters, sorts or groups
    // on them.
    let rows = admin
        .query(request(&format!(
            "SELECT name, notes FROM {JOB} WHERE id = '{}'",
            boiler.public_id
        )))
        .await
        .expect("notes selected");
    assert_eq!(
        rows.rows[0]["notes"],
        json!("Pressure is low.\nValve replaced.")
    );
    for q in [
        format!("SELECT id FROM {JOB} WHERE notes = 'x'"),
        format!("SELECT id FROM {JOB} ORDER BY notes"),
        format!("SELECT notes, COUNT() FROM {JOB} GROUP BY notes"),
    ] {
        let refused = admin.query(request(&q)).await.expect_err(&q);
        assert_eq!(
            issues(refused)[0].1,
            "query.field_not_indexed",
            "{q}: long text is not filterable"
        );
    }
    // Formulas do not read notes.
    let mut formula = super::field("echo", FieldType::Formula);
    formula.formula = Some("notes".into());
    formula.formula_type = Some(FieldType::Text);
    assert!(admin.create_field(JOB, formula, context()).await.is_err());

    // --- Turning notes off -------------------------------------------------
    let off = turn(&admin, false).await;
    assert!(!off.notes_enabled);
    assert!(!admin.describe(JOB).await.expect("describe").0.notes_enabled);
    let hidden = admin
        .get_record(JOB, &boiler.public_id, false)
        .await
        .expect("read");
    assert_eq!(hidden.notes, None, "hidden in reads");
    let listed = admin
        .list_records(JOB, ListRecords::default())
        .await
        .expect("list");
    assert!(listed.records.iter().all(|record| record.notes.is_none()));
    let refused = admin
        .update_record(
            JOB,
            &boiler.public_id,
            hidden.version,
            &body(json!({"notes": "written while off"})),
            context(),
        )
        .await
        .expect_err("refused while off");
    assert_eq!(
        issues(refused),
        vec![("notes".to_owned(), "records.field_unknown")]
    );
    let refused = admin
        .create_record(JOB, &body(json!({"name": "New", "notes": "x"})), context())
        .await
        .expect_err("refused on create while off");
    assert_eq!(
        issues(refused),
        vec![("notes".to_owned(), "records.field_unknown")]
    );
    let refused = admin
        .query(request(&format!("SELECT notes FROM {JOB}")))
        .await
        .expect_err("unknown while off");
    assert_eq!(issues(refused)[0].1, "query.field_unknown");
    assert!(found(&admin, "valve").await.is_empty(), "not searchable");
    assert!(
        note_history(&admin, &boiler.public_id).await.is_empty(),
        "hidden in history"
    );
    // Other changes keep what the record holds.
    let renamed = admin
        .update_record(
            JOB,
            &boiler.public_id,
            hidden.version,
            &body(json!({"name": "Boiler service"})),
            context(),
        )
        .await
        .expect("renamed while off");
    assert_eq!(renamed.notes, None);

    // --- Turning notes on again ---------------------------------------------
    turn(&admin, true).await;
    let back = admin
        .get_record(JOB, &boiler.public_id, false)
        .await
        .expect("read");
    assert_eq!(
        back.notes.as_deref(),
        Some("Pressure is low.\nValve replaced."),
        "kept while off"
    );
    assert_eq!(found(&admin, "valve").await, vec![boiler.public_id.clone()]);
    assert_eq!(note_history(&admin, &boiler.public_id).await.len(), 1);
}

/// A device's replica: notes travel only while they are on, and merge like
/// the name. The server is another workspace in the same store.
pub async fn replica(store: Arc<dyn ObjectStore>) {
    let member = Uuid::now_v7();
    let server = service(
        &store,
        caller(Uuid::now_v7(), member, &ADMIN_PERMISSIONS, &[]),
    );
    let device = service(
        &store,
        caller(Uuid::now_v7(), member, &ADMIN_PERMISSIONS, &[]),
    )
    .with_replica()
    .with_client_ids();
    server
        .create_object(object("job", "Job"), context())
        .await
        .expect("job");
    let definitions = |server: ObjectService, device: ObjectService| async move {
        let (job, _) = server.describe(JOB).await.expect("describe");
        device
            .apply_remote_definitions(&[RemoteObject::from_definition(
                &job,
                AccessFlags::FULL,
                None,
            )])
            .await
            .expect("definitions");
    };
    definitions(server.clone(), device.clone()).await;
    // A new object is marked for its records to be read in full.
    assert_eq!(
        device.pending_record_loads().await.expect("loads"),
        vec![JOB.to_owned()]
    );
    device.finish_record_load(JOB).await.expect("finished");
    let made = server
        .create_record(
            JOB,
            &body(json!({"name": "Boiler", "notes": "Gate code 4512."})),
            context(),
        )
        .await
        .expect("server record");
    device
        .apply_remote(JOB, &remote(&made), None)
        .await
        .expect("pulled");
    let id = made.public_id.clone();
    let local = device.get_record(JOB, &id, false).await.expect("local");
    assert_eq!(local.notes.as_deref(), Some("Gate code 4512."));

    // Notes both sides changed differently are the member's to choose, as
    // the name is.
    device
        .update_record(
            JOB,
            &id,
            local.version,
            &body(json!({"notes": "Gate code 4512. Dog in the yard."})),
            context(),
        )
        .await
        .expect("edited on the device");
    let on_server = server.get_record(JOB, &id, false).await.expect("server");
    let on_server = server
        .update_record(
            JOB,
            &id,
            on_server.version,
            &body(json!({"notes": "Gate code 9001."})),
            context(),
        )
        .await
        .expect("edited on the server");
    let merge = device
        .merge_remote(JOB, &remote(&on_server))
        .await
        .expect("merge");
    assert_eq!(
        merge.conflicts,
        vec![FieldConflict {
            field: "notes".into(),
            base: json!("Gate code 4512."),
            local: json!("Gate code 4512. Dog in the yard."),
            server: json!("Gate code 9001."),
        }]
    );
    let keep_local = Choices {
        fields: [("notes".to_owned(), Side::Local)].into(),
        ..Choices::default()
    };
    device
        .settle(JOB, &remote(&on_server), &keep_local, context())
        .await
        .expect("settled");
    let batch = device.push_queue().await.expect("queue");
    assert!(flush(&device, &server, &batch).await.failed.is_empty());
    assert_eq!(
        server
            .get_record(JOB, &id, false)
            .await
            .expect("server")
            .notes
            .as_deref(),
        Some("Gate code 4512. Dog in the yard.")
    );

    // Turned off on the server, the device lets its copy go and finds
    // nothing in it.
    turn(&server, false).await;
    definitions(server.clone(), device.clone()).await;
    let local = device.get_record(JOB, &id, false).await.expect("local");
    assert_eq!(local.notes, None);
    assert!(device
        .pending_record_loads()
        .await
        .expect("reloads")
        .is_empty());
    let held = device
        .list_records(JOB, ListRecords::default())
        .await
        .expect("list");
    assert!(held.records.iter().all(|record| record.notes.is_none()));
    assert!(found(&device, "dog").await.is_empty());
    let server_copy = remote(&server.get_record(JOB, &id, false).await.expect("server"));
    assert_eq!(server_copy.notes, None, "the server sends none while off");

    // Turned on again, the copy the device holds takes them back, though
    // the record's version did not move.
    turn(&server, true).await;
    definitions(server.clone(), device.clone()).await;
    // The object is marked for its records to be read again, until the
    // reading says it is done, whatever the setting does in between.
    assert_eq!(
        device.pending_record_loads().await.expect("reloads"),
        vec![JOB.to_owned()]
    );
    turn(&server, false).await;
    definitions(server.clone(), device.clone()).await;
    assert_eq!(
        device.pending_record_loads().await.expect("reloads"),
        vec![JOB.to_owned()]
    );
    turn(&server, true).await;
    definitions(server.clone(), device.clone()).await;
    let server_copy = remote(&server.get_record(JOB, &id, false).await.expect("server"));
    assert!(matches!(
        device
            .apply_remote(JOB, &server_copy, None)
            .await
            .expect("pulled again"),
        Applied::Updated(_)
    ));
    let local = device.get_record(JOB, &id, false).await.expect("local");
    assert_eq!(
        local.notes.as_deref(),
        Some("Gate code 4512. Dog in the yard.")
    );
    assert_eq!(found(&device, "dog").await, vec![id.clone()]);
    assert!(device.push_queue().await.expect("queue").is_empty());
    device.finish_record_load(JOB).await.expect("finished");
    assert!(device
        .pending_record_loads()
        .await
        .expect("reloads")
        .is_empty());

    // An object the device no longer holds keeps no mark.
    turn(&server, false).await;
    definitions(server.clone(), device.clone()).await;
    turn(&server, true).await;
    definitions(server.clone(), device.clone()).await;
    device.apply_remote_definitions(&[]).await.expect("retired");
    assert!(device
        .pending_record_loads()
        .await
        .expect("reloads")
        .is_empty());
}
