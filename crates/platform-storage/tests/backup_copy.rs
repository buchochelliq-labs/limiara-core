//! Encrypted copies of a workspace file, for export and restore (ADR 0024,
//! "Export to Files and backup to a folder"). Run with
//! `--features encryption`.
#![cfg(feature = "encryption")]

use platform_storage::keys::{DatabaseKey, MemoryKeys};
use platform_storage::sqlite::{SqliteStoreError, SqliteTenantDatabases, TenantMigration};
use sqlx::Row;
use std::sync::Arc;
use uuid::Uuid;

const NOTES: TenantMigration = TenantMigration {
    owner: "test.notes",
    id: "0001_notes",
    sql: "CREATE TABLE notes (tenant_id TEXT NOT NULL, body TEXT NOT NULL)",
};
const TAGS: TenantMigration = TenantMigration {
    owner: "test.notes",
    id: "0002_tags",
    sql: "CREATE TABLE tags (tenant_id TEXT NOT NULL, name TEXT NOT NULL)",
};

const SECRET: &str = "the vault code is 4711";
const MANIFEST: &str = r#"{"workspace":"Harbour"}"#;

fn databases(
    directory: &std::path::Path,
    migrations: &[TenantMigration],
) -> (SqliteTenantDatabases, Arc<MemoryKeys>) {
    let keys = Arc::new(MemoryKeys::new());
    let databases = SqliteTenantDatabases::new(directory, migrations).with_keys(keys.clone());
    (databases, keys)
}

async fn write_note(databases: &SqliteTenantDatabases, tenant: Uuid) {
    let mut tx = databases.begin(tenant).await.expect("transaction");
    sqlx::query("INSERT INTO notes (tenant_id, body) VALUES (?1, ?2)")
        .bind(tenant.to_string())
        .bind(SECRET)
        .execute(&mut *tx)
        .await
        .expect("insert");
    tx.commit().await.expect("commit");
}

async fn tables(databases: &SqliteTenantDatabases, tenant: Uuid) -> Vec<String> {
    let pool = databases.pool(tenant).await.expect("pool");
    sqlx::query("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .fetch_all(&pool)
        .await
        .expect("tables")
        .into_iter()
        .map(|row| row.get(0))
        .collect()
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// A workspace with one note, exported with `key` to `backup.sqlite` in
/// its own directory.
async fn exported(
    migrations: &[TenantMigration],
    key: &DatabaseKey,
) -> (tempfile::TempDir, std::path::PathBuf, Uuid) {
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), migrations);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let backup = directory.path().join("backup.sqlite");
    source
        .export_copy(tenant, &backup, key, MANIFEST)
        .await
        .expect("export");
    source.close_all().await;
    (directory, backup, tenant)
}

#[tokio::test]
async fn a_copy_restores_under_the_workspaces_own_key() {
    let key = DatabaseKey::generate();
    let (directory, backup, tenant) = exported(&[NOTES], &key).await;

    // The copy holds neither the data nor SQLite's plain header.
    let bytes = std::fs::read(&backup).expect("backup");
    assert!(
        !contains(&bytes, SECRET.as_bytes()),
        "plaintext in the copy"
    );
    assert!(
        !contains(&bytes, b"SQLite format 3"),
        "plain header in the copy"
    );

    let (restored, keys) = databases(&directory.path().join("restored"), &[NOTES]);
    let manifest = restored
        .import_copy(tenant, &backup, &key)
        .await
        .expect("import");
    assert_eq!(manifest, MANIFEST);
    assert!(
        keys.holds(tenant).await,
        "the restored file has its own key"
    );
    let pool = restored.pool(tenant).await.expect("pool");
    let body: String = sqlx::query("SELECT body FROM notes")
        .fetch_one(&pool)
        .await
        .expect("note")
        .get(0);
    assert_eq!(body, SECRET);
    // The manifest belongs to the copy, not the workspace.
    assert!(!tables(&restored, tenant)
        .await
        .contains(&"backup_manifest".to_owned()));
    restored.close_all().await;

    // The backup's key does not open the restored file.
    let other = Arc::new(MemoryKeys::new());
    other.set(tenant, key.clone()).await;
    let with_backup_key =
        SqliteTenantDatabases::new(directory.path().join("restored"), &[NOTES]).with_keys(other);
    assert!(matches!(
        with_backup_key.pool(tenant).await,
        Err(SqliteStoreError::Key)
    ));
}

#[tokio::test]
async fn a_wrong_key_restores_nothing() {
    let (directory, backup, tenant) = exported(&[NOTES], &DatabaseKey::generate()).await;
    let (restored, keys) = databases(&directory.path().join("restored"), &[NOTES]);
    assert!(matches!(
        restored
            .import_copy(tenant, &backup, &DatabaseKey::generate())
            .await,
        Err(SqliteStoreError::NotACopy)
    ));
    assert!(!restored.path_for(tenant).exists(), "no file is left");
    assert!(!keys.holds(tenant).await, "no key is left");
}

#[tokio::test]
async fn a_workspace_file_is_not_a_copy() {
    let directory = tempfile::tempdir().expect("dir");
    let (live, live_keys) = databases(&directory.path().join("live"), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&live, tenant).await;
    live.close_all().await;
    // Even with the key that opens it.
    let key = {
        use platform_storage::keys::DatabaseKeys;
        live_keys.key(tenant).await.expect("key")
    };
    let (restored, _) = databases(&directory.path().join("restored"), &[NOTES]);
    assert!(matches!(
        restored
            .import_copy(tenant, &live.path_for(tenant), &key)
            .await,
        Err(SqliteStoreError::NotACopy)
    ));
    assert!(!restored.path_for(tenant).exists());
}

#[tokio::test]
async fn a_copy_from_a_newer_app_is_refused() {
    let key = DatabaseKey::generate();
    let (directory, backup, tenant) = exported(&[NOTES, TAGS], &key).await;
    let (restored, keys) = databases(&directory.path().join("restored"), &[NOTES]);
    assert!(matches!(
        restored.import_copy(tenant, &backup, &key).await,
        Err(SqliteStoreError::NewerCopy)
    ));
    assert!(!restored.path_for(tenant).exists());
    assert!(!keys.holds(tenant).await);
}

#[tokio::test]
async fn a_copy_from_an_older_app_gains_the_missing_migrations() {
    let key = DatabaseKey::generate();
    let (directory, backup, tenant) = exported(&[NOTES], &key).await;
    let (restored, _) = databases(&directory.path().join("restored"), &[NOTES, TAGS]);
    restored
        .import_copy(tenant, &backup, &key)
        .await
        .expect("import");
    assert!(tables(&restored, tenant).await.contains(&"tags".to_owned()));
}

/// An opening that was cut short leaves an empty file, which holds nothing
/// to lose: a restore goes on. Anything in the file or its log refuses it.
#[tokio::test]
async fn a_restore_goes_on_over_an_empty_file_only() {
    let key = DatabaseKey::generate();
    let (directory, backup, tenant) = exported(&[NOTES], &key).await;
    for (file, log, restores) in [
        (&b""[..], None, true),
        (b"", Some(&b""[..]), true),
        (b"", Some(b"x"), false),
        (b"x", None, false),
    ] {
        let place = directory.path().join(Uuid::now_v7().to_string());
        std::fs::create_dir(&place).expect("directory");
        let (restored, _) = databases(&place, &[NOTES]);
        let path = restored.path_for(tenant);
        let mut wal = path.clone().into_os_string();
        wal.push("-wal");
        std::fs::write(&path, file).expect("file");
        if let Some(log) = log {
            std::fs::write(&wal, log).expect("log");
        }
        let ended = restored.import_copy(tenant, &backup, &key).await;
        if restores {
            ended.expect("restored");
            assert!(tables(&restored, tenant).await.contains(&"notes".into()));
        } else {
            assert!(matches!(ended, Err(SqliteStoreError::Exists)), "{ended:?}");
            assert_eq!(std::fs::read(&path).expect("file"), file);
            assert_eq!(std::fs::read(&wal).ok().as_deref(), log);
        }
        restored.close_all().await;
    }
}

#[tokio::test]
async fn neither_overwrites_a_file() {
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(directory.path(), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let key = DatabaseKey::generate();
    let backup = directory.path().join("backup.sqlite");
    std::fs::write(&backup, b"someone else's file").expect("file");
    // Exporting onto a file that is there.
    assert!(matches!(
        source.export_copy(tenant, &backup, &key, MANIFEST).await,
        Err(SqliteStoreError::Exists)
    ));
    assert_eq!(
        std::fs::read(&backup).expect("kept"),
        b"someone else's file"
    );
    // Restoring a workspace that is there.
    std::fs::remove_file(&backup).expect("remove");
    source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    assert!(matches!(
        source.import_copy(tenant, &backup, &key).await,
        Err(SqliteStoreError::Exists)
    ));
    let pool = source.pool(tenant).await.expect("still opens");
    let count: i64 = sqlx::query("SELECT count(*) FROM notes")
        .fetch_one(&pool)
        .await
        .expect("count")
        .get(0);
    assert_eq!(count, 1);
}

#[tokio::test]
async fn the_workspace_stays_usable_after_an_export() {
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(directory.path(), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let key = DatabaseKey::generate();
    for name in ["one.sqlite", "two.sqlite"] {
        source
            .export_copy(tenant, &directory.path().join(name), &key, MANIFEST)
            .await
            .expect("export");
        // No connection is left with the copy attached.
        write_note(&source, tenant).await;
    }
    let pool = source.pool(tenant).await.expect("pool");
    let attached: Vec<String> = sqlx::query("PRAGMA database_list")
        .fetch_all(&pool)
        .await
        .expect("databases")
        .into_iter()
        .map(|row| row.get(1))
        .collect();
    assert_eq!(attached, ["main"]);
}

#[tokio::test]
async fn the_manifest_is_read_before_restoring() {
    let directory = tempfile::tempdir().expect("dir");
    let (live, _) = databases(&directory.path().join("live"), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&live, tenant).await;
    let key = DatabaseKey::generate();
    let backup = directory.path().join("backup.copy");
    live.export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");

    let (elsewhere, _) = databases(&directory.path().join("elsewhere"), &[NOTES]);
    assert_eq!(
        elsewhere
            .read_copy_manifest(&backup, &key)
            .await
            .expect("manifest"),
        MANIFEST
    );
    // Nothing was restored by reading it.
    assert!(!elsewhere.path_for(tenant).exists());
    assert!(matches!(
        elsewhere
            .read_copy_manifest(&backup, &DatabaseKey::generate())
            .await,
        Err(SqliteStoreError::NotACopy)
    ));
    assert!(matches!(
        elsewhere
            .read_copy_manifest(&directory.path().join("absent"), &key)
            .await,
        Err(SqliteStoreError::NotACopy)
    ));
    let (older, _) = databases(&directory.path().join("older"), &[]);
    assert!(matches!(
        older.read_copy_manifest(&backup, &key).await,
        Err(SqliteStoreError::NewerCopy)
    ));
}

#[tokio::test]
async fn a_workspace_reopened_without_creating_files_is_still_copied() {
    let directory = tempfile::tempdir().expect("dir");
    let keys = Arc::new(MemoryKeys::new());
    let tenant = Uuid::now_v7();
    {
        let live = SqliteTenantDatabases::new(directory.path(), &[NOTES]).with_keys(keys.clone());
        write_note(&live, tenant).await;
        live.close_all().await;
    }
    // As after a restart: the file is opened only if it is there.
    let reopened = SqliteTenantDatabases::new(directory.path(), &[NOTES])
        .with_keys(keys.clone())
        .existing_only();
    let key = DatabaseKey::generate();
    let backup = directory.path().join("backup.copy");
    reopened
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    assert_eq!(
        reopened
            .read_copy_manifest(&backup, &key)
            .await
            .expect("manifest"),
        MANIFEST
    );
    // A second copy to the same name is refused, and the first is kept.
    assert!(matches!(
        reopened.export_copy(tenant, &backup, &key, MANIFEST).await,
        Err(SqliteStoreError::Exists)
    ));
    assert!(reopened.read_copy_manifest(&backup, &key).await.is_ok());
}

#[tokio::test]
async fn a_workspace_just_made_is_copied() {
    let directory = tempfile::tempdir().expect("dir");
    let (live, _) = databases(directory.path(), &[NOTES, TAGS]);
    let tenant = Uuid::now_v7();
    // Made and migrated on one connection; the copy may use another, which
    // has not seen the tables yet.
    live.create(tenant).await.expect("create");
    let key = DatabaseKey::generate();
    for copy in 0..4 {
        let backup = directory.path().join(format!("backup-{copy}.copy"));
        live.export_copy(tenant, &backup, &key, MANIFEST)
            .await
            .expect("export");
    }
}

#[tokio::test]
async fn tables_cleared_in_copies_are_empty_in_the_copy_and_kept_in_the_file() {
    let key = DatabaseKey::generate();
    let directory = tempfile::tempdir().expect("dir");
    let keys = Arc::new(MemoryKeys::new());
    // `tags` is cleared in copies; `missing` is a table the file lacks.
    let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES, TAGS])
        .with_keys(keys)
        .clearing_in_copies(&["tags", "missing"]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let mut tx = source.begin(tenant).await.expect("transaction");
    sqlx::query("INSERT INTO tags (tenant_id, name) VALUES (?1, 'private draft text')")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tag");
    tx.commit().await.expect("commit");
    let backup = directory.path().join("backup.sqlite");
    source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    let pool = source.pool(tenant).await.expect("pool");
    let live: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(live, 1, "the workspace's own file keeps them");
    source.close_all().await;

    let (restored, _) = databases(&directory.path().join("restored"), &[NOTES, TAGS]);
    restored
        .import_copy(tenant, &backup, &key)
        .await
        .expect("import");
    let pool = restored.pool(tenant).await.expect("pool");
    let copied: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(copied, 0, "the copy holds none");
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(notes, 1, "everything else is copied");
    restored.close_all().await;
}

#[tokio::test]
async fn tables_cleared_in_restored_files_are_empty_before_the_first_opening() {
    let key = DatabaseKey::generate();
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), &[NOTES, TAGS]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let mut tx = source.begin(tenant).await.expect("transaction");
    sqlx::query("INSERT INTO tags (tenant_id, name) VALUES (?1, 'told on this device')")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("tag");
    tx.commit().await.expect("commit");
    let backup = directory.path().join("backup.sqlite");
    source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    source.close_all().await;

    // `missing` is a table the copy lacks, as an older app's copy would.
    let restored = SqliteTenantDatabases::new(directory.path().join("restored"), &[NOTES, TAGS])
        .with_keys(Arc::new(MemoryKeys::new()))
        .clearing_in_restored(&["tags", "missing"]);
    restored
        .import_copy(tenant, &backup, &key)
        .await
        .expect("import");
    let pool = restored.pool(tenant).await.expect("pool");
    for (table, rows) in [("tags", 0), ("notes", 1)] {
        let found: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(found, rows, "{table}");
    }
    restored.close_all().await;

    // A name that is not a table's refuses the restore and leaves nothing.
    let refused = SqliteTenantDatabases::new(directory.path().join("refused"), &[NOTES, TAGS])
        .with_keys(Arc::new(MemoryKeys::new()))
        .clearing_in_restored(&["tags; DROP TABLE notes"]);
    assert!(matches!(
        refused.import_copy(tenant, &backup, &key).await,
        Err(SqliteStoreError::NotATableName(_))
    ));
    assert!(!refused.path_for(tenant).exists());
}

#[tokio::test]
async fn a_cleared_table_that_is_not_a_plain_name_refuses_the_copy() {
    let key = DatabaseKey::generate();
    let directory = tempfile::tempdir().expect("dir");
    let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES])
        .with_keys(Arc::new(MemoryKeys::new()))
        .clearing_in_copies(&["notes; DROP TABLE notes"]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let backup = directory.path().join("backup.sqlite");
    let refused = source.export_copy(tenant, &backup, &key, MANIFEST).await;
    assert!(
        matches!(&refused, Err(SqliteStoreError::NotATableName(name)) if name == "notes; DROP TABLE notes"),
        "{refused:?}"
    );
    assert!(!backup.exists(), "a refused copy is removed");
    source.close_all().await;
}

/// A cleared table's rows leave nothing in the copy: opened with its key,
/// it has no free pages that held them, nor the pages themselves.
#[tokio::test]
async fn a_copy_keeps_no_pages_of_the_tables_it_clears() {
    let key = DatabaseKey::from_bytes([7; 32]);
    let directory = tempfile::tempdir().expect("dir");
    let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES, TAGS])
        .with_keys(Arc::new(MemoryKeys::new()))
        .clearing_in_copies(&["tags"]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    // Large enough to take many pages.
    let draft = "draft text 9931 ".repeat(20_000);
    let mut tx = source.begin(tenant).await.expect("transaction");
    sqlx::query("INSERT INTO tags (tenant_id, name) VALUES (?1, ?2)")
        .bind(tenant.to_string())
        .bind(&draft)
        .execute(&mut *tx)
        .await
        .expect("tag");
    tx.commit().await.expect("commit");
    let backup = directory.path().join("backup.sqlite");
    source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    source.close_all().await;

    let hex: String = key
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&backup)
        .pragma("key", format!("\"x'{hex}'\""));
    let mut copy = sqlx::ConnectOptions::connect(&options)
        .await
        .expect("open the copy");
    let free: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(&mut copy)
        .await
        .expect("freelist");
    assert_eq!(free, 0, "no free pages are left in the copy");
    let pages: i64 = sqlx::query_scalar("PRAGMA page_count")
        .fetch_one(&mut copy)
        .await
        .expect("pages");
    assert!(pages < 20, "{pages} pages: the rows' pages are gone");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&mut copy)
        .await
        .expect("count");
    assert_eq!(left, 0);
    sqlx::Connection::close(copy).await.expect("close");
}

/// Table names that are not plain lowercase names are refused before
/// anything is written.
#[tokio::test]
async fn every_kind_of_table_name_that_is_not_plain_is_refused() {
    const NAMES: [&[&str]; 6] = [
        &["Notes"],
        &["copy.notes"],
        &["\"notes\""],
        &[""],
        &["notes1"],
        &["no tes"],
    ];
    for tables in NAMES {
        let name = tables[0];
        let key = DatabaseKey::generate();
        let directory = tempfile::tempdir().expect("dir");
        let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES])
            .with_keys(Arc::new(MemoryKeys::new()))
            .clearing_in_copies(tables);
        let tenant = Uuid::now_v7();
        write_note(&source, tenant).await;
        let backup = directory.path().join("backup.sqlite");
        let refused = source.export_copy(tenant, &backup, &key, MANIFEST).await;
        assert!(
            matches!(&refused, Err(SqliteStoreError::NotATableName(refused)) if refused == name),
            "{name:?}: {refused:?}"
        );
        assert!(!backup.exists());
        source.close_all().await;
    }
}

/// Table names are refused before anything is written: a destination
/// whose directory does not exist answers with the name, not with the
/// failure to make a file there.
#[tokio::test]
async fn table_names_are_refused_before_any_file_is_made() {
    let directory = tempfile::tempdir().expect("dir");
    let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES])
        .with_keys(Arc::new(MemoryKeys::new()))
        .clearing_in_copies(&["Notes"]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let backup = directory.path().join("absent").join("backup.sqlite");
    let refused = source
        .export_copy(tenant, &backup, &DatabaseKey::generate(), MANIFEST)
        .await;
    assert!(
        matches!(&refused, Err(SqliteStoreError::NotATableName(_))),
        "{refused:?}"
    );
    source.close_all().await;
}

/// A path that names no file is refused as such, not as one that is not
/// Unicode.
#[tokio::test]
async fn a_destination_that_names_no_file_is_refused() {
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let refused = source
        .export_copy(
            tenant,
            &directory.path().join(".."),
            &DatabaseKey::generate(),
            MANIFEST,
        )
        .await;
    assert!(
        matches!(&refused, Err(SqliteStoreError::NotAFilePath)),
        "{refused:?}"
    );
    source.close_all().await;
}

/// Something that is not a file at the temporary name is an I/O failure,
/// not a destination that is already there.
#[tokio::test]
async fn a_directory_at_the_temporary_name_is_not_reported_as_the_destination() {
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    std::fs::create_dir(directory.path().join(".backup.sqlite.partial")).expect("directory");
    let backup = directory.path().join("backup.sqlite");
    let refused = source
        .export_copy(tenant, &backup, &DatabaseKey::generate(), MANIFEST)
        .await;
    assert!(
        matches!(&refused, Err(SqliteStoreError::Io(_))),
        "{refused:?}"
    );
    assert!(!backup.exists());
    source.close_all().await;
}

/// A cleared table that sits before a large kept one: its pages are in
/// the middle of the file, so the kept table's pages are moved into them
/// rather than the file only being cut short. The copy has no free pages
/// and keeps every kept row.
#[tokio::test]
async fn a_cleared_table_before_a_kept_one_leaves_no_free_pages() {
    let key = DatabaseKey::from_bytes([9; 32]);
    let directory = tempfile::tempdir().expect("dir");
    let source = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES, TAGS])
        .with_keys(Arc::new(MemoryKeys::new()))
        .clearing_in_copies(&["notes"]);
    let tenant = Uuid::now_v7();
    let mut tx = source.begin(tenant).await.expect("transaction");
    for index in 0..40 {
        sqlx::query("INSERT INTO notes (tenant_id, body) VALUES (?1, ?2)")
            .bind(tenant.to_string())
            .bind(format!("{index} {}", "cleared ".repeat(1_000)))
            .execute(&mut *tx)
            .await
            .expect("note");
    }
    for index in 0..40 {
        sqlx::query("INSERT INTO tags (tenant_id, name) VALUES (?1, ?2)")
            .bind(tenant.to_string())
            .bind(format!("{index} {}", "kept ".repeat(1_000)))
            .execute(&mut *tx)
            .await
            .expect("tag");
    }
    tx.commit().await.expect("commit");
    let backup = directory.path().join("backup.sqlite");
    source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    source.close_all().await;

    let hex: String = key
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&backup)
        .pragma("key", format!("\"x'{hex}'\""));
    let mut copy = sqlx::ConnectOptions::connect(&options)
        .await
        .expect("open the copy");
    let free: i64 = sqlx::query_scalar("PRAGMA freelist_count")
        .fetch_one(&mut copy)
        .await
        .expect("freelist");
    assert_eq!(free, 0);
    let kept: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&mut copy)
        .await
        .expect("tags");
    assert_eq!(kept, 40);
    let cleared: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&mut copy)
        .await
        .expect("notes");
    assert_eq!(cleared, 0);
    let check: String = sqlx::query_scalar("PRAGMA integrity_check")
        .fetch_one(&mut copy)
        .await
        .expect("check");
    assert_eq!(check, "ok");
}

/// The copy is written under a hidden temporary name beside the
/// destination and appears at its own name only once complete. A
/// temporary file a crash left behind is removed by the next export.
#[tokio::test]
async fn a_copy_appears_at_its_name_only_once_complete() {
    let key = DatabaseKey::generate();
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let backup = directory.path().join("backup.sqlite");
    let partial = directory.path().join(".backup.sqlite.partial");
    std::fs::write(&partial, b"half a copy from a crash").expect("leftover");
    source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .expect("export");
    assert!(backup.exists());
    assert!(!partial.exists(), "the leftover is gone");
    source.close_all().await;
}

/// A copy that fails once its data is written (here, the workspace already
/// holds a table named like the manifest) leaves nothing at its name, nor
/// under the temporary one.
#[tokio::test]
async fn a_copy_that_fails_late_leaves_no_file() {
    const CLASH: TenantMigration = TenantMigration {
        owner: "test.notes",
        id: "0003_clash",
        sql: "CREATE TABLE backup_manifest (format INTEGER)",
    };
    let key = DatabaseKey::generate();
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), &[NOTES, CLASH]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let backup = directory.path().join("backup.sqlite");
    assert!(source
        .export_copy(tenant, &backup, &key, MANIFEST)
        .await
        .is_err());
    let left: Vec<_> = std::fs::read_dir(directory.path())
        .expect("dir")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name())
        .filter(|name| name != "live")
        .collect();
    assert!(left.is_empty(), "{left:?}");
    source.close_all().await;
}

/// A destination that is not valid Unicode is refused as such.
#[cfg(unix)]
#[tokio::test]
async fn a_destination_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let key = DatabaseKey::generate();
    let directory = tempfile::tempdir().expect("dir");
    let (source, _) = databases(&directory.path().join("live"), &[NOTES]);
    let tenant = Uuid::now_v7();
    write_note(&source, tenant).await;
    let backup = directory
        .path()
        .join(std::ffi::OsStr::from_bytes(b"backup-\xff.sqlite"));
    let refused = source.export_copy(tenant, &backup, &key, MANIFEST).await;
    assert!(
        matches!(refused, Err(SqliteStoreError::NotUnicodePath)),
        "{refused:?}"
    );
    assert!(!backup.exists());
    source.close_all().await;
}

#[tokio::test]
async fn a_workspace_that_holds_files_is_not_copied_without_them() {
    const FILES: TenantMigration = TenantMigration {
        owner: "test.files",
        id: "0001_files",
        sql: "CREATE TABLE held_files (tenant_id TEXT NOT NULL, sealing_key BLOB)",
    };
    let directory = tempfile::tempdir().expect("dir");
    let databases = SqliteTenantDatabases::new(directory.path().join("live"), &[NOTES, FILES])
        .with_keys(Arc::new(MemoryKeys::new()))
        .with_file_keys_in("held_files");
    let tenant = Uuid::now_v7();
    write_note(&databases, tenant).await;
    let key = DatabaseKey::generate();
    let copy = |name: &str| directory.path().join(name);
    // A marker without a key holds no file.
    for (value, expected) in [(None, true), (Some(vec![7_u8; 32]), false)] {
        let mut tx = databases.begin(tenant).await.expect("transaction");
        sqlx::query("INSERT INTO held_files (tenant_id, sealing_key) VALUES (?1, ?2)")
            .bind(tenant.to_string())
            .bind(value)
            .execute(&mut *tx)
            .await
            .expect("row");
        tx.commit().await.expect("commit");
        let path = copy(&format!("{expected}.sqlite"));
        let copied = databases.export_copy(tenant, &path, &key, MANIFEST).await;
        if expected {
            copied.expect("copied");
        } else {
            assert!(matches!(copied, Err(SqliteStoreError::FilesNotCopied)));
        }
        assert_eq!(path.exists(), expected);
    }
    // Only the first copy is in the folder: nothing half made stays.
    let left = std::fs::read_dir(directory.path())
        .expect("folder")
        .filter(|entry| entry.as_ref().is_ok_and(|entry| entry.path().is_file()))
        .count();
    assert_eq!(left, 1);
    databases.close_all().await;
}

/// Files as an app that was ended leaves them: `write` runs in a transaction
/// on a new file under the workspace's key, and what is on disk then is the
/// workspace's. `committed` ends the transaction first.
async fn left_behind(
    databases: &SqliteTenantDatabases,
    keys: &MemoryKeys,
    tenant: Uuid,
    committed: bool,
) {
    use platform_storage::keys::DatabaseKeys as _;
    use sqlx::{ConnectOptions as _, Connection as _};
    let key = keys.key(tenant).await.expect("key");
    let hex: String = key.as_bytes().iter().map(|b| format!("{b:02x}")).collect();
    let scratch = tempfile::tempdir().expect("dir");
    let made = scratch.path().join("made.sqlite");
    let mut file = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&made)
        .create_if_missing(true)
        .pragma("key", format!("\"x'{hex}'\""))
        // So small that the pages are written before the commit.
        .pragma("cache_size", "2")
        .connect()
        .await
        .expect("made");
    let mut tx = file.begin().await.expect("begin");
    for statement in [
        "CREATE TABLE notes (body TEXT NOT NULL)",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO notes SELECT hex(randomblob(200)) FROM n",
    ] {
        sqlx::query(statement)
            .execute(&mut *tx)
            .await
            .expect(statement);
    }
    if committed {
        tx.commit().await.expect("commit");
    } else {
        std::mem::forget(tx);
    }
    let place = databases.path_for(tenant);
    std::fs::create_dir_all(place.parent().expect("directory")).expect("directory");
    std::fs::copy(&made, &place).expect("file");
    assert!(std::fs::metadata(&place).expect("file").len() > 100_000);
    if !committed {
        let mut journal = place.into_os_string();
        journal.push("-journal");
        std::fs::copy(scratch.path().join("made.sqlite-journal"), &journal).expect("journal");
        assert!(std::fs::metadata(&journal).expect("journal").len() > 0);
    }
    let _ = file.close().await;
}

/// A file written in part holds no table once its journal is rolled back; a
/// whole one does; and one that does not open says so. Neither is changed.
#[tokio::test]
async fn a_file_left_behind_says_whether_it_holds_tables() {
    let directory = tempfile::tempdir().expect("dir");
    let (files, keys) = databases(directory.path(), &[NOTES]);
    let tenant = Uuid::now_v7();
    assert!(files.holds_nothing(tenant));
    assert!(matches!(
        files.holds_tables(tenant).await,
        Err(SqliteStoreError::Missing)
    ));
    left_behind(&files, &keys, tenant, false).await;
    assert!(!files.holds_nothing(tenant));
    assert!(!files.holds_tables(tenant).await.expect("opens"));

    let whole = Uuid::now_v7();
    left_behind(&files, &keys, whole, true).await;
    let before = std::fs::read(files.path_for(whole)).expect("file");
    assert!(files.holds_tables(whole).await.expect("opens"));
    assert_eq!(std::fs::read(files.path_for(whole)).expect("file"), before);

    let other = Uuid::now_v7();
    std::fs::write(files.path_for(other), [7_u8; 8192]).expect("file");
    assert!(!files.holds_nothing(other));
    assert!(matches!(
        files.holds_tables(other).await,
        Err(SqliteStoreError::Key)
    ));
    assert_eq!(
        std::fs::read(files.path_for(other)).expect("file"),
        [7_u8; 8192]
    );
    // An empty file is none, unless a log says there was more.
    let empty = Uuid::now_v7();
    std::fs::write(files.path_for(empty), "").expect("file");
    assert!(files.holds_nothing(empty));
    let mut journal = files.path_for(empty).into_os_string();
    journal.push("-journal");
    std::fs::write(&journal, "x").expect("journal");
    assert!(!files.holds_nothing(empty));
    files.wipe(empty).await.expect("wiped");
    assert!(!std::path::Path::new(&journal).exists());
}
