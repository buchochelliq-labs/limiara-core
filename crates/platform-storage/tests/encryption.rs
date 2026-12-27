//! Workspace files encrypted with SQLCipher (ADR 0024, "Encryption at
//! rest"). Run with `--features encryption`.
#![cfg(feature = "encryption")]

use async_trait::async_trait;
use platform_storage::keys::{DatabaseKey, DatabaseKeys, KeyError, MemoryKeys};
use platform_storage::sqlite::{SqliteStoreError, SqliteTenantDatabases, TenantMigration};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection, Row};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use uuid::Uuid;

const NOTES: &[TenantMigration] = &[TenantMigration {
    owner: "test.notes",
    id: "0001_notes",
    sql: "CREATE TABLE notes (tenant_id TEXT NOT NULL, body TEXT NOT NULL)",
}];

const SECRET: &str = "the vault code is 4711";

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

async fn read_note(databases: &SqliteTenantDatabases, tenant: Uuid) -> String {
    let pool = databases.pool(tenant).await.expect("pool");
    sqlx::query("SELECT body FROM notes")
        .fetch_one(&pool)
        .await
        .expect("note")
        .get(0)
}

/// Every byte of the workspace's file and its write-ahead log.
fn raw_bytes(databases: &SqliteTenantDatabases, tenant: Uuid) -> Vec<u8> {
    let path = databases.path_for(tenant);
    let mut bytes = std::fs::read(&path).expect("database file");
    let mut wal = path.into_os_string();
    wal.push("-wal");
    if let Ok(log) = std::fs::read(&wal) {
        bytes.extend(log);
    }
    bytes
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn a_workspace_file_is_unreadable_without_its_key() {
    let directory = tempfile::tempdir().expect("dir");
    let keys = Arc::new(MemoryKeys::new());
    let tenant = Uuid::now_v7();
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES).with_keys(keys.clone());
    write_note(&databases, tenant).await;
    assert_eq!(read_note(&databases, tenant).await, SECRET);

    // Neither the data nor SQLite's header is in the file or its log.
    let bytes = raw_bytes(&databases, tenant);
    assert!(!contains(&bytes, SECRET.as_bytes()), "plaintext on disk");
    assert!(!contains(&bytes, b"SQLite format 3"), "plain SQLite header");

    // The same key opens it again, as after a restart.
    let reopened = SqliteTenantDatabases::new(directory.path(), NOTES).with_keys(keys.clone());
    assert_eq!(read_note(&reopened, tenant).await, SECRET);

    // Another key, or none, does not.
    let wrong = Arc::new(MemoryKeys::new());
    wrong.set(tenant, DatabaseKey::generate()).await;
    let with_wrong_key = SqliteTenantDatabases::new(directory.path(), NOTES).with_keys(wrong);
    assert!(matches!(
        with_wrong_key.pool(tenant).await,
        Err(SqliteStoreError::Key)
    ));
    let plain = SqliteConnectOptions::new()
        .filename(databases.path_for(tenant))
        .connect()
        .await;
    let unreadable = match plain {
        Ok(mut connection) => {
            let failed = sqlx::query("SELECT count(*) FROM sqlite_master")
                .fetch_one(&mut connection)
                .await
                .is_err();
            connection.close().await.expect("close");
            failed
        }
        Err(_) => true,
    };
    assert!(unreadable, "a plain connection read the encrypted file");
    // Closed before the test ends, so no connection is still closing on
    // its own thread when the test process exits.
    for files in [&databases, &reopened, &with_wrong_key] {
        files.close_all().await;
    }
}

#[tokio::test]
async fn a_wipe_deletes_the_files_and_destroys_the_key() {
    let directory = tempfile::tempdir().expect("dir");
    let keys = Arc::new(MemoryKeys::new());
    let tenant = Uuid::now_v7();
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES).with_keys(keys.clone());
    write_note(&databases, tenant).await;
    assert!(keys.holds(tenant).await);

    databases.wipe(tenant).await.expect("wipe");
    assert!(!databases.path_for(tenant).exists());
    let mut wal = databases.path_for(tenant).into_os_string();
    wal.push("-wal");
    assert!(!std::path::Path::new(&wal).exists());
    assert!(!keys.holds(tenant).await);

    // Made again, the workspace starts empty, with a new key.
    let pool = databases.create(tenant).await.expect("fresh pool");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, 0);
    assert!(keys.holds(tenant).await);
    databases.close_all().await;
}

#[tokio::test]
async fn a_wipe_destroys_the_key_even_when_a_file_cannot_be_deleted() {
    let directory = tempfile::tempdir().expect("dir");
    let keys = Arc::new(MemoryKeys::new());
    let tenant = Uuid::now_v7();
    keys.set(tenant, DatabaseKey::generate()).await;
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES).with_keys(keys.clone());
    // A write-ahead log the wipe cannot delete: a directory that is not empty.
    let mut wal = databases.path_for(tenant).into_os_string();
    wal.push("-wal");
    std::fs::create_dir(&wal).expect("blocking directory");
    std::fs::write(std::path::Path::new(&wal).join("held"), b"x").expect("file");

    assert!(
        databases.wipe(tenant).await.is_err(),
        "the failed delete is reported"
    );
    assert!(
        !keys.holds(tenant).await,
        "the key survived a failed delete"
    );
}

/// A keystore whose `destroy` takes a while, as a platform keystore may.
struct SlowKeys(MemoryKeys);

#[async_trait]
impl DatabaseKeys for SlowKeys {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        self.0.key(tenant_id).await
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        self.0.destroy(tenant_id).await
    }
}

#[tokio::test]
async fn a_workspace_made_during_a_wipe_waits_for_it() {
    let directory = tempfile::tempdir().expect("dir");
    let keys = Arc::new(SlowKeys(MemoryKeys::new()));
    let tenant = Uuid::now_v7();
    let databases =
        Arc::new(SqliteTenantDatabases::new(directory.path(), NOTES).with_keys(keys.clone()));
    write_note(&databases, tenant).await;

    let wiping = {
        let databases = databases.clone();
        tokio::spawn(async move { databases.wipe(tenant).await })
    };
    // Mid-wipe: the files are gone and the keystore is destroying the key.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let pool = databases.create(tenant).await.expect("made after the wipe");
    wiping.await.expect("join").expect("wipe");

    // The pool opened after the wipe, under a new key that the keystore
    // still holds, so what is written now stays readable.
    assert!(
        keys.0.holds(tenant).await,
        "the open file's key was destroyed"
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(count, 0, "the old workspace survived the wipe");
    databases.close_all().await;
}

/// A keystore that holds one call until told to go on, as one that is stuck
/// does, and answers the others.
#[derive(Default)]
struct HeldKeys {
    keys: MemoryKeys,
    hold: AtomicBool,
    asked: tokio::sync::Notify,
    go: tokio::sync::Notify,
}

impl HeldKeys {
    fn holding() -> Arc<Self> {
        let keys = Self::default();
        keys.hold.store(true, Ordering::SeqCst);
        Arc::new(keys)
    }
}

#[async_trait]
impl DatabaseKeys for HeldKeys {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        if self.hold.swap(false, Ordering::SeqCst) {
            self.asked.notify_one();
            self.go.notified().await;
        }
        self.keys.key(tenant_id).await
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        self.keys.destroy(tenant_id).await
    }
}

/// Databases whose wipe soon gives up waiting.
fn impatient(directory: &std::path::Path, keys: &Arc<HeldKeys>) -> Arc<SqliteTenantDatabases> {
    let short = std::time::Duration::from_millis(50);
    Arc::new(
        SqliteTenantDatabases::new(directory, NOTES)
            .with_keys(keys.clone())
            .waiting_at_most(short, short),
    )
}

/// `databases` opening `tenant` in a task, stuck in the keystore.
async fn stuck_opening(
    databases: &Arc<SqliteTenantDatabases>,
    keys: &HeldKeys,
    tenant: Uuid,
) -> tokio::task::JoinHandle<Result<(), SqliteStoreError>> {
    let databases = databases.clone();
    let opening = tokio::spawn(async move { databases.create(tenant).await.map(|_| ()) });
    keys.asked.notified().await;
    opening
}

/// A wipe does not wait for ever behind an opening that is stuck, and that
/// opening leaves no file and no key once it goes on.
#[tokio::test]
async fn an_opening_a_wipe_did_not_wait_for_makes_no_file() {
    let directory = tempfile::tempdir().expect("dir");
    let keys = HeldKeys::holding();
    let tenant = Uuid::now_v7();
    let databases = impatient(directory.path(), &keys);
    let opening = stuck_opening(&databases, &keys, tenant).await;
    databases.wipe(tenant).await.expect("wipe");
    keys.go.notify_one();
    let ended = opening.await.expect("task");
    assert!(matches!(ended, Err(SqliteStoreError::Missing)), "{ended:?}");
    assert!(!databases.path_for(tenant).exists(), "the file came back");
    assert!(!keys.keys.holds(tenant).await, "the key came back");
}

/// The workspace may start again while that opening is still stuck: made
/// by other databases, as when the member signs in again, or restored. The
/// key is then the new workspace's, and stays.
#[tokio::test]
async fn an_opening_a_wipe_did_not_wait_for_leaves_a_new_workspace_its_key() {
    for restored in [false, true] {
        let directory = tempfile::tempdir().expect("dir");
        let tenant = Uuid::now_v7();
        let copy = directory.path().join("copy");
        let copy_key = DatabaseKey::generate();
        if restored {
            let source = SqliteTenantDatabases::new(directory.path().join("source"), NOTES)
                .with_keys(Arc::new(MemoryKeys::new()));
            write_note(&source, tenant).await;
            source
                .export_copy(tenant, &copy, &copy_key, "{}")
                .await
                .expect("copy");
            source.close_all().await;
        }
        let keys = HeldKeys::holding();
        let databases = impatient(directory.path(), &keys);
        let opening = stuck_opening(&databases, &keys, tenant).await;
        databases.wipe(tenant).await.expect("wipe");

        let again = impatient(directory.path(), &keys);
        if restored {
            again
                .import_copy(tenant, &copy, &copy_key)
                .await
                .expect("restored");
        } else {
            again.create(tenant).await.expect("made");
            write_note(&again, tenant).await;
        }
        keys.go.notify_one();
        let ended = opening.await.expect("task");
        assert!(matches!(ended, Err(SqliteStoreError::Missing)), "{ended:?}");
        assert!(keys.keys.holds(tenant).await, "restored: {restored}");
        again.close_all().await;

        // It opens at the next launch, with what was written.
        let relaunched = impatient(directory.path(), &keys);
        let pool = relaunched.pool(tenant).await.expect("opens");
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(count, 1, "restored: {restored}");
        relaunched.close_all().await;
    }
}

/// A local workspace's key is made before it is restored, which waits for
/// the opening that is still stuck. The key stays the one that was made.
#[tokio::test]
async fn a_key_made_for_a_restore_outlives_an_opening_a_wipe_did_not_wait_for() {
    let directory = tempfile::tempdir().expect("dir");
    let tenant = Uuid::now_v7();
    let copy = directory.path().join("copy");
    let copy_key = DatabaseKey::generate();
    let source = SqliteTenantDatabases::new(directory.path().join("source"), NOTES)
        .with_keys(Arc::new(MemoryKeys::new()));
    write_note(&source, tenant).await;
    source
        .export_copy(tenant, &copy, &copy_key, "{}")
        .await
        .expect("copy");
    source.close_all().await;

    let keys = HeldKeys::holding();
    let databases = impatient(directory.path(), &keys);
    let opening = stuck_opening(&databases, &keys, tenant).await;
    databases.wipe(tenant).await.expect("wipe");

    databases.starting(tenant).await;
    let made = keys.keys.key(tenant).await.expect("made");
    let restoring = {
        let databases = databases.clone();
        tokio::spawn(async move { databases.import_copy(tenant, &copy, &copy_key).await })
    };
    // One thread: the restore waits for the opening once this goes on.
    tokio::task::yield_now().await;
    keys.go.notify_one();
    let ended = opening.await.expect("task");
    assert!(matches!(ended, Err(SqliteStoreError::Missing)), "{ended:?}");
    restoring.await.expect("task").expect("restored");
    let now = keys.keys.key(tenant).await.expect("kept");
    assert_eq!(made.as_bytes(), now.as_bytes(), "the key was destroyed");
    databases.close_all().await;
}

/// Whoever already waited when a wipe ran out of time comes before the
/// wiped database is closed, and does not get it.
#[tokio::test]
async fn a_request_that_waited_before_a_wipe_does_not_get_the_wiped_database() {
    for make in [false, true] {
        let directory = tempfile::tempdir().expect("dir");
        let keys = Arc::new(HeldKeys::default());
        let (tenant, other) = (Uuid::now_v7(), Uuid::now_v7());
        let databases = impatient(directory.path(), &keys);
        write_note(&databases, tenant).await;
        // Holds the open databases meanwhile.
        keys.hold.store(true, Ordering::SeqCst);
        let opening = stuck_opening(&databases, &keys, other).await;
        let waiting = {
            let databases = databases.clone();
            tokio::spawn(async move {
                let pool = match make {
                    true => databases.create(tenant).await?,
                    false => databases.pool(tenant).await?,
                };
                let count: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
                    .fetch_one(&pool)
                    .await?;
                Ok::<_, SqliteStoreError>(count)
            })
        };
        // One thread: the task has asked, and waits, once this goes on.
        tokio::task::yield_now().await;
        databases.wipe(tenant).await.expect("wipe");
        keys.go.notify_one();
        opening.await.expect("task").expect("the other one opens");
        let ended = waiting.await.expect("task");
        match make {
            true => assert!(matches!(ended, Ok(0)), "{ended:?}"),
            false => assert!(matches!(ended, Err(SqliteStoreError::Missing)), "{ended:?}"),
        }
        databases.close_all().await;
    }
}
