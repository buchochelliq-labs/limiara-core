//! What the recycle bin's purge and the end of the 15 days do with records'
//! files (ADR 0055 §5), through the engine on SQLite, the only store that
//! keeps files.

use async_trait::async_trait;
use platform_objects::record_files::{AttachFile, RecordFile, RecordFiles};
use platform_objects::recycle_bin::PURGE_BUDGET;
use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::*;
use platform_storage::files::FileVariant;
use platform_storage::sqlite::SqliteTenantDatabases;
use serde_json::json;
use std::future::Future as _;
use std::sync::Arc;
use uuid::Uuid;

struct NoReference;

#[async_trait]
impl AttachFile for NoReference {
    async fn attach(&mut self, _: &mut dyn ObjectTx, _: &RecordFile) -> Result<(), ObjectError> {
        Ok(())
    }
}

struct Workspace {
    _directory: tempfile::TempDir,
    databases: Arc<SqliteTenantDatabases>,
    store: Arc<dyn ObjectStore>,
    files: RecordFiles,
    engine: ObjectService,
    id: Uuid,
    field: FieldDefinition,
}

fn context() -> MutationContext {
    MutationContext::new(Uuid::now_v7())
}

fn body(value: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    value.as_object().cloned().expect("an object")
}

fn from<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> T {
    serde_json::from_value(value).expect("a definition")
}

impl Workspace {
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let id = Uuid::now_v7();
        let engine = ObjectService::new(
            store.clone(),
            ObjectCaller::new(
                id,
                Uuid::now_v7(),
                [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                    .map(str::to_owned)
                    .into(),
                Vec::new(),
            )
            .in_person(),
        );
        engine
            .create_object(
                from(json!({"name": "note", "label": "Note", "plural_label": "Notes"})),
                context(),
            )
            .await
            .expect("object");
        // No field type holds files yet, so any field stands for one.
        let field = engine
            .create_field(
                "custom:note",
                from(json!({"name": "held", "label": "Held", "field_type": "text"})),
                context(),
            )
            .await
            .expect("field");
        Self {
            files: RecordFiles::new(store.clone(), Arc::new(databases.files().clone()), id),
            _directory: directory,
            databases,
            store,
            engine,
            id,
            field,
        }
    }

    async fn record(&self) -> Record {
        self.engine
            .create_record("custom:note", &body(json!({"name": "A note"})), context())
            .await
            .expect("record")
    }

    async fn delete(&self, record: &Record) -> Record {
        self.engine
            .delete_record("custom:note", &record.public_id, record.version, context())
            .await
            .expect("deleted")
    }

    async fn file(&self, record: &Record) -> Uuid {
        let mut pending = self
            .files
            .prepare(
                record.id,
                self.field.id,
                b"content".to_vec(),
                Some(b"small".to_vec()),
            )
            .expect("prepared");
        self.files
            .save(&mut pending, &mut NoReference)
            .await
            .expect("saved")
            .id
    }

    async fn reads(&self, id: Uuid) -> bool {
        self.files.read(id, FileVariant::Original).await.is_ok()
    }

    fn preview_on_disk(&self, id: Uuid) -> bool {
        self.databases
            .files()
            .folder_for(self.id)
            .join(format!("{id}.preview"))
            .exists()
    }

    fn on_disk(&self, id: Uuid) -> bool {
        self.databases
            .files()
            .folder_for(self.id)
            .join(id.to_string())
            .exists()
    }

    async fn row(&self, id: Uuid) -> Option<RecordFile> {
        let mut tx = self.store.begin(self.id).await.expect("tx");
        let row = tx.record_file(id).await.expect("row");
        tx.commit().await.expect("commit");
        row
    }

    async fn purge(&self, days: i64) -> u64 {
        let now = chrono::Utc::now() + chrono::TimeDelta::days(days);
        purge_recycle_bin(self.store.clone(), self.id, now, PURGE_BUDGET)
            .await
            .expect("purge")
            .purged
    }

    async fn remove(&self, id: Uuid, days_ago: Option<i64>) {
        let at = days_ago.map(|days| chrono::Utc::now() - chrono::TimeDelta::days(days));
        let mut tx = self.store.begin(self.id).await.expect("tx");
        assert!(tx.set_file_removed(id, at).await.expect("removed"));
        tx.commit().await.expect("commit");
    }

    /// Erases what was removed 15 days before `days` days from now.
    async fn erase_removed(&self, days: i64, limit: u32) -> u64 {
        let before = chrono::Utc::now() + chrono::TimeDelta::days(days) - RECYCLE_BIN_RETENTION;
        let mut tx = self.store.begin(self.id).await.expect("tx");
        let erased = tx
            .erase_removed_files(before, limit)
            .await
            .expect("erase removed");
        tx.commit().await.expect("commit");
        erased
    }
}

#[tokio::test]
async fn a_purge_erases_the_records_files_and_keeps_their_markers() {
    let workspace = Workspace::new().await;
    let (going, staying) = (workspace.record().await, workspace.record().await);
    let gone = [workspace.file(&going).await, workspace.file(&going).await];
    let kept = workspace.file(&staying).await;
    // One of them was removed from the record before.
    workspace.remove(gone[1], Some(1)).await;
    let going = workspace.delete(&going).await;
    // Kept while it is in the recycle bin, and undeleting brings them back.
    assert_eq!(workspace.purge(14).await, 0);
    for id in gone {
        assert!(workspace.reads(id).await);
    }
    let going = workspace
        .engine
        .undelete_record("custom:note", &going.public_id, going.version, context())
        .await
        .expect("undeleted");
    assert_eq!(workspace.purge(40).await, 0);
    assert!(workspace.reads(gone[0]).await);
    workspace.delete(&going).await;

    assert_eq!(workspace.purge(16).await, 1);
    for id in gone {
        assert!(!workspace.on_disk(id), "the file went with the commit");
        let marker = workspace.row(id).await.expect("a marker");
        assert_eq!((marker.key, marker.sha256), (None, None));
    }
    assert!(workspace.reads(kept).await);
    assert!(workspace.row(kept).await.expect("a row").key.is_some());
}

#[tokio::test]
async fn a_removed_file_is_kept_fifteen_days_and_can_be_put_back_meanwhile() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    let held = workspace.file(&record).await;
    let mut removed = Vec::new();
    for _ in 0..3 {
        let id = workspace.file(&record).await;
        workspace.remove(id, Some(1)).await;
        removed.push(id);
    }
    assert_eq!(workspace.erase_removed(13, 100).await, 0);
    assert!(workspace.reads(removed[0]).await);
    workspace.remove(removed[0], None).await;
    // In batches, and never one that is held.
    assert_eq!(workspace.erase_removed(15, 1).await, 1);
    assert_eq!(workspace.erase_removed(15, 100).await, 1);
    assert_eq!(workspace.erase_removed(15, 100).await, 0);
    for id in [held, removed[0]] {
        assert!(workspace.reads(id).await);
    }
    for id in &removed[1..] {
        assert!(!workspace.on_disk(*id));
        assert!(workspace.row(*id).await.expect("a marker").key.is_none());
    }
}

#[tokio::test]
async fn files_of_a_deleted_field_or_object_go_fifteen_days_later() {
    for whole_object in [false, true] {
        let workspace = Workspace::new().await;
        let record = workspace.record().await;
        let id = workspace.file(&record).await;
        if whole_object {
            let (object, _) = workspace.engine.describe("custom:note").await.expect("it");
            workspace
                .engine
                .delete_object("custom:note", object.version, context())
                .await
                .expect("deleted");
        } else {
            workspace
                .engine
                .delete_field(
                    "custom:note",
                    &workspace.field.api_name,
                    workspace.field.version,
                    context(),
                )
                .await
                .expect("deleted");
        }
        assert_eq!(workspace.erase_removed(14, 100).await, 0);
        assert!(workspace.reads(id).await);
        assert_eq!(workspace.erase_removed(16, 100).await, 1);
        assert!(!workspace.on_disk(id));
    }
}

#[tokio::test]
async fn files_a_turned_off_plugin_hides_are_kept_until_it_is_on_again() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    let id = workspace.file(&record).await;
    workspace.remove(id, Some(100)).await;
    let pool = workspace.databases.pool(workspace.id).await.expect("pool");
    // Its own object, and a field it adds to another's.
    for table in ["object_definitions", "field_definitions"] {
        let suspend = |value: i64| {
            sqlx::query(match (table, value) {
                ("object_definitions", 1) => "UPDATE object_definitions SET suspended = 1",
                ("object_definitions", _) => "UPDATE object_definitions SET suspended = 0",
                (_, 1) => "UPDATE field_definitions SET suspended = 1",
                _ => "UPDATE field_definitions SET suspended = 0",
            })
            .execute(&pool)
        };
        suspend(1).await.expect("off");
        assert_eq!(workspace.erase_removed(0, 100).await, 0, "{table}");
        suspend(0).await.expect("on");
    }
    assert!(workspace.reads(id).await);
    assert_eq!(workspace.erase_removed(0, 100).await, 1);
}

#[tokio::test]
async fn a_file_is_out_of_reach_of_another_workspace() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    let id = workspace.file(&record).await;
    let other = Uuid::now_v7();
    let files = RecordFiles::new(
        workspace.store.clone(),
        Arc::new(workspace.databases.files().clone()),
        other,
    );
    assert!(files.read(id, FileVariant::Original).await.is_err());
    let mut tx = workspace.store.begin(other).await.expect("tx");
    assert!(tx.record_file(id).await.expect("row").is_none());
    assert_eq!(tx.erase_files(&[id]).await.expect("erase"), 0);
    tx.commit().await.expect("commit");
    assert!(workspace.reads(id).await);
}

/// What a phone has when it takes this version: the file of `schema`, with
/// the rows of `workspace` that it has room for.
async fn with_schema(workspace: Workspace, schema: &str) -> Workspace {
    let last = SQLITE_MIGRATIONS
        .iter()
        .position(|migration| migration.id.starts_with(schema))
        .expect("a schema");
    let directory = tempfile::tempdir().expect("dir");
    let older = SqliteTenantDatabases::new(directory.path(), &SQLITE_MIGRATIONS[..=last]);
    let pool = older.pool(workspace.id).await.expect("pool");
    let path = workspace.databases.path_for(workspace.id);
    {
        let mut file = pool.acquire().await.expect("connection");
        sqlx::raw_sql(&format!(
            "PRAGMA foreign_keys = OFF; ATTACH '{}' AS now",
            path.display()
        ))
        .execute(&mut *file)
        .await
        .expect("attach");
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM main.sqlite_master WHERE type = 'table' \
             AND name NOT LIKE 'sqlite_%' AND name <> 'migration_ledger'",
        )
        .fetch_all(&mut *file)
        .await
        .expect("tables");
        for table in tables {
            let columns: String = sqlx::query_scalar(&format!(
                "SELECT group_concat(name, ', ') FROM pragma_table_info('{table}', 'main') \
                 WHERE name IN (SELECT name FROM pragma_table_info('{table}', 'now'))"
            ))
            .fetch_one(&mut *file)
            .await
            .expect("columns");
            sqlx::raw_sql(&format!(
                "DELETE FROM main.{table}; \
                 INSERT INTO main.{table} ({columns}) SELECT {columns} FROM now.{table}"
            ))
            .execute(&mut *file)
            .await
            .expect("rows");
        }
        sqlx::raw_sql("DETACH now; PRAGMA foreign_keys = ON")
            .execute(&mut *file)
            .await
            .expect("detach");
    }
    older.close_all().await;
    workspace.databases.close_all().await;
    for end in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{end}", path.display()));
    }
    std::fs::copy(older.path_for(workspace.id), &path).expect("the older file");
    let databases = Arc::new(SqliteTenantDatabases::new(
        workspace._directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    Workspace {
        files: RecordFiles::new(
            store.clone(),
            Arc::new(databases.files().clone()),
            workspace.id,
        ),
        engine: ObjectService::new(store.clone(), workspace.engine.caller().clone()),
        databases,
        store,
        ..workspace
    }
}

/// Files and who deleted a record are kept in one store: an upgrade from
/// the schema before the deleter, and from the last one released before
/// both, keeps what is in the bin and says who deleted it.
#[tokio::test]
async fn an_older_workspace_gains_the_deleter_and_keeps_its_files() {
    for (schema, has_files) in [("0079_", true), ("0074_", false)] {
        let workspace = Workspace::new().await;
        let deleter = workspace.engine.caller().user_id();
        let live = workspace.record().await;
        let binned = workspace.record().await;
        let mut held = Vec::new();
        if has_files {
            held = vec![workspace.file(&live).await, workspace.file(&binned).await];
        }
        workspace.delete(&binned).await;

        let workspace = with_schema(workspace, schema).await;
        let page = workspace
            .engine
            .bin_records(BinRequest::default())
            .await
            .expect("the bin");
        assert_eq!(page.rows.len(), 1, "{schema}");
        assert_eq!(page.rows[0].public_id, binned.public_id, "{schema}");
        assert_eq!(page.rows[0].deleted_by, Some(deleter), "{schema}");
        for id in &held {
            assert!(workspace.reads(*id).await, "{schema}");
        }
        // The upgraded workspace takes files, and the purge takes theirs.
        let last = workspace.file(&live).await;
        assert!(workspace.reads(last).await, "{schema}");
        assert_eq!(workspace.purge(16).await, 1, "{schema}");
        if has_files {
            assert!(workspace.reads(held[0]).await);
            assert!(!workspace.on_disk(held[1]));
        }
    }
}

fn chosen(record: &Record, version: i64) -> BinDeletion {
    BinDeletion {
        record: BinChoice {
            object: "custom:note".into(),
            public_id: record.public_id.clone(),
            version,
        },
        linked: 0,
    }
}

/// Deleting for good and emptying the bin erase the files and thumbnails of
/// what goes once it has gone, and of nothing else (ADR 0056 §5).
#[tokio::test]
async fn deleting_for_good_and_emptying_erase_the_files_of_what_goes() {
    let workspace = Workspace::new().await;
    let mut held = Vec::new();
    for _ in 0..4 {
        let record = workspace.record().await;
        let file = workspace.file(&record).await;
        held.push((record, file));
    }
    let kept = |id: Uuid| workspace.on_disk(id) && workspace.preview_on_disk(id);
    let gone = |id: Uuid| !workspace.on_disk(id) && !workspace.preview_on_disk(id);
    let [first, second, third, live] = [0, 1, 2, 3].map(|number| held[number].1);
    for (record, _) in held.iter_mut().take(3) {
        *record = workspace.delete(record).await;
    }
    let engine = &workspace.engine;

    // Refused: at another version, and by a member who may not.
    let refused = engine
        .delete_from_bin(&[chosen(&held[0].0, held[0].0.version - 1)], context())
        .await
        .expect("answer");
    assert_eq!(refused.records, [Err(BinStays::VersionConflict)]);
    let member = ObjectService::new(
        workspace.store.clone(),
        ObjectCaller::new(workspace.id, Uuid::now_v7(), Default::default(), Vec::new()).in_person(),
    );
    let request = [chosen(&held[0].0, held[0].0.version)];
    assert!(member.delete_from_bin(&request, context()).await.is_err());
    assert!(workspace.reads(first).await && kept(first));

    let done = engine
        .delete_from_bin(&request, context())
        .await
        .expect("answer");
    assert_eq!((done.deleted, done.records), (1, vec![Ok(0)]));
    assert!(gone(first));
    let marker = workspace.row(first).await.expect("a marker");
    assert_eq!((marker.key, marker.sha256), (None, None));
    assert!([second, third, live].into_iter().all(kept));

    // A count that no longer matches erases nothing either.
    let asked = engine.ask_to_empty_bin().await.expect("question");
    let mut batch = BinBatch {
        cutoff: asked.cutoff,
        count: 1,
        fingerprint: Some(asked.fingerprint.clone()),
        cursor: None,
    };
    assert!(engine.empty_bin(&batch, context()).await.is_err());
    assert!([second, third, live].into_iter().all(kept));
    batch.count = asked.counts.going;
    let done = engine.empty_bin(&batch, context()).await.expect("emptied");
    assert_eq!((done.deleted, done.remaining), (2, 0));
    assert!(gone(second) && gone(third));
    assert!(workspace.reads(live).await && kept(live));
}

/// A removal that fails after the files' keys were erased is undone whole.
#[tokio::test]
async fn deleting_for_good_that_is_undone_erases_no_file() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    let file = workspace.file(&record).await;
    let record = workspace.delete(&record).await;
    let pool = workspace.databases.pool(workspace.id).await.expect("pool");
    // The audit entry is written last, after the records and files.
    sqlx::query(
        "CREATE TRIGGER crash BEFORE INSERT ON audit_log \
         WHEN NEW.action = 'records.recycle_bin.deleted_for_good' \
         BEGIN SELECT RAISE(ABORT, 'the phone died'); END",
    )
    .execute(&pool)
    .await
    .expect("trigger");
    let request = [chosen(&record, record.version)];
    let asked = workspace.engine.ask_to_empty_bin().await.expect("question");
    let batch = BinBatch {
        cutoff: asked.cutoff,
        count: 1,
        fingerprint: Some(asked.fingerprint.clone()),
        cursor: None,
    };
    let engine = &workspace.engine;
    assert!(engine.delete_from_bin(&request, context()).await.is_err());
    assert!(engine.empty_bin(&batch, context()).await.is_err());
    assert!(workspace.reads(file).await);
    assert!(workspace.on_disk(file) && workspace.preview_on_disk(file));

    sqlx::query("DROP TRIGGER crash")
        .execute(&pool)
        .await
        .expect("mended");
    let done = engine.empty_bin(&batch, context()).await.expect("emptied");
    assert_eq!(done.deleted, 1);
    assert!(!workspace.on_disk(file) && !workspace.preview_on_disk(file));
}

/// Given up at any moment, as when the phone locks, each batch leaves the
/// record with its file or neither.
#[tokio::test]
async fn emptying_cut_short_at_any_moment_loses_and_orphans_nothing() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    let file = workspace.file(&record).await;
    workspace.delete(&record).await;
    let asked = workspace.engine.ask_to_empty_bin().await.expect("question");
    let batch = BinBatch {
        cutoff: asked.cutoff,
        count: 1,
        fingerprint: Some(asked.fingerprint.clone()),
        cursor: None,
    };
    let mut cuts = 0;
    while workspace.row(file).await.expect("row").key.is_some() {
        assert!(workspace.reads(file).await, "lost after {cuts} steps");
        let mut tx = workspace.store.begin_read(workspace.id).await.expect("tx");
        assert!(tx.record_by_id(record.id).await.expect("read").is_some());
        drop(tx);
        cuts += 1;
        let mut emptying = Box::pin(workspace.engine.empty_bin(&batch, context()));
        let mut left = cuts;
        std::future::poll_fn(|cx| match left {
            0 => std::task::Poll::Ready(()),
            _ => {
                left -= 1;
                emptying.as_mut().poll(cx).map(|done| {
                    done.expect("emptied");
                })
            }
        })
        .await;
    }
    assert!(cuts > 10, "cut only {cuts} times");
    let mut tx = workspace.store.begin_read(workspace.id).await.expect("tx");
    assert!(tx.record_by_id(record.id).await.expect("read").is_none());
}

/// Files of a deleted field wait like the others, and are kept like them
/// while a plugin that is off hides the field or its object.
#[tokio::test]
async fn files_of_a_deleted_field_are_kept_while_a_plugin_that_is_off_hides_it() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    let id = workspace.file(&record).await;
    let field = &workspace.field;
    let deleted =
        workspace
            .engine
            .delete_field("custom:note", &field.api_name, field.version, context());
    deleted.await.expect("deleted");
    let pool = workspace.databases.pool(workspace.id).await.expect("pool");
    for (off, on) in [
        (
            "UPDATE object_definitions SET suspended = 1",
            "UPDATE object_definitions SET suspended = 0",
        ),
        (
            "UPDATE field_definitions SET suspended = 1",
            "UPDATE field_definitions SET suspended = 0",
        ),
    ] {
        sqlx::query(off).execute(&pool).await.expect("off");
        assert_eq!(workspace.erase_removed(16, 100).await, 0, "{off}");
        let mut tx = workspace.store.begin(workspace.id).await.expect("tx");
        assert_eq!(tx.waiting_files(None).await.expect("waiting"), [], "{off}");
        drop(tx);
        sqlx::query(on).execute(&pool).await.expect("on");
    }
    assert!(workspace.reads(id).await);
    assert_eq!(workspace.erase_removed(16, 100).await, 1);
}

#[tokio::test]
async fn a_purge_counts_the_files_that_went() {
    let workspace = Workspace::new().await;
    let record = workspace.record().await;
    for _ in 0..2 {
        workspace.file(&record).await;
    }
    workspace.delete(&record).await;
    let later = chrono::Utc::now() + chrono::TimeDelta::days(16);
    let pass = purge_recycle_bin(workspace.store.clone(), workspace.id, later, PURGE_BUDGET);
    let pass = pass.await.expect("purge");
    assert_eq!((pass.purged, pass.files), (1, 2));
}
