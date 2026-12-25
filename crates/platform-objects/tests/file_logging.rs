//! What a log says of erased files: how many, and never which (ADR 0055
//! §5). Its own test binary, because it installs the process's global
//! subscriber.

use async_trait::async_trait;
use platform_objects::record_files::{AttachFile, Markers, RecordFile, RecordFiles};
use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::*;
use platform_storage::sqlite::SqliteTenantDatabases;
use serde_json::json;
use std::io::Write;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log buffer").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct NoReference;

#[async_trait]
impl AttachFile for NoReference {
    async fn attach(&mut self, _: &mut dyn ObjectTx, _: &RecordFile) -> Result<(), ObjectError> {
        Ok(())
    }
}

#[tokio::test]
async fn erased_files_are_logged_by_number_alone() {
    let captured = Captured::default();
    let writer = captured.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .expect("subscriber");

    let directory = tempfile::tempdir().expect("dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let (tenant, record, field) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let files = RecordFiles::new(store.clone(), Arc::new(databases.files().clone()), tenant);
    databases.pool(tenant).await.expect("workspace");
    let mut ids = Vec::new();
    for _ in 0..3 {
        let mut pending = files
            .prepare(record, field, b"content".to_vec(), None)
            .expect("prepared");
        let saved = files.save(&mut pending, &mut NoReference).await;
        ids.push(saved.expect("saved").id);
    }
    // Undone, so nothing was erased and nothing is said.
    let mut tx = store.begin(tenant).await.expect("tx");
    assert_eq!(tx.erase_files(&ids).await.expect("erased"), 3);
    assert_eq!(tx.files_erased(), 3);
    drop(tx);
    let logs = || String::from_utf8_lossy(&captured.0.lock().expect("logs")).into_owned();
    assert!(!logs().contains("erased"), "{}", logs());

    let mut tx = store.begin(tenant).await.expect("tx");
    assert_eq!(tx.erase_files(&ids[..2]).await.expect("erased"), 2);
    tx.commit().await.expect("commit");
    assert!(logs().contains("files erased files=2"), "{}", logs());

    // Nor does the sweep, which erases the one whose record is gone and
    // deletes one that no row knows.
    let folder = databases.files().folder_for(tenant);
    let unknown = Uuid::now_v7();
    std::fs::write(folder.join(unknown.to_string()), "sealed").expect("left behind");
    let swept = files.sweep(Markers::Keep).await.expect("sweep");
    assert_eq!((swept.erased, swept.deleted), (1, 1));
    let logs = logs();
    assert!(logs.contains("files erased files=1"), "{logs}");
    assert!(logs.contains("deleted=1"), "{logs}");
    for id in ids.iter().chain([&tenant, &record, &field, &unknown]) {
        assert!(!logs.contains(&id.to_string()), "{id} in {logs}");
        assert!(!logs.contains(&id.simple().to_string()), "{id} in {logs}");
    }
    let path = directory.path().to_string_lossy().into_owned();
    assert!(!logs.contains(&path), "{logs}");
}

#[tokio::test]
async fn a_workspaces_purge_counts_the_files_that_went() {
    let directory = tempfile::tempdir().expect("dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let tenant = Uuid::now_v7();
    let caller = ObjectCaller::new(
        tenant,
        Uuid::now_v7(),
        [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
            .map(str::to_owned)
            .into(),
        Vec::new(),
    );
    let owner = ObjectService::new(store.clone(), caller);
    let context = || MutationContext::new(Uuid::now_v7());
    let object = json!({"name": "note", "label": "Note", "plural_label": "Notes"});
    let object = serde_json::from_value(object).expect("object");
    owner.create_object(object, context()).await.expect("note");
    let body = json!({"name": "Old"});
    let body = body.as_object().expect("body");
    let note = owner.create_record("custom:note", body, context());
    let note = note.await.expect("record");
    let files = RecordFiles::new(store.clone(), Arc::new(databases.files().clone()), tenant);
    for _ in 0..2 {
        let mut pending = files
            .prepare(note.id, Uuid::now_v7(), b"content".to_vec(), None)
            .expect("prepared");
        let saved = files.save(&mut pending, &mut NoReference).await;
        saved.expect("saved");
    }
    owner
        .delete_record("custom:note", &note.public_id, note.version, context())
        .await
        .expect("deleted");
    let later = chrono::Utc::now() + chrono::TimeDelta::days(16);
    let budget = platform_objects::recycle_bin::PURGE_BUDGET;
    let pass = purge_recycle_bin(store, tenant, later, budget).await;
    let pass = pass.expect("purge");
    assert_eq!((pass.purged, pass.files), (1, 2));
}
