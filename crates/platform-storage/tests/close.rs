//! Closing a workspace's file closes every connection to it before the
//! call returns, so a wipe never deletes files that a connection still
//! holds open and a workspace created afterwards at the same path is not
//! touched when that connection finally closes.

use platform_storage::sqlite::{SqliteStoreError, SqliteTenantDatabases, TenantMigration};
use sqlx::ConnectOptions;
use std::path::Path;
use uuid::Uuid;

const NOTES: &[TenantMigration] = &[TenantMigration {
    owner: "test.notes",
    id: "0001_notes",
    sql: "CREATE TABLE notes (tenant_id TEXT NOT NULL, body TEXT NOT NULL)",
}];

/// How many of this process's open files are inside `directory`. Linux
/// lists them under `/proc/self/fd`; elsewhere the count is not available
/// and only the data checks run.
fn open_files_in(directory: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|entry| std::fs::read_link(entry.path()).ok())
        .filter(|target| target.starts_with(directory))
        .count()
}

/// Keeps the workspace's connections busy, so that the close below meets
/// connections on their way back to the pool, until the pool is closed.
async fn keep_busy(
    databases: &SqliteTenantDatabases,
    tenant: Uuid,
) -> Vec<tokio::task::JoinHandle<()>> {
    let pool = databases.pool(tenant).await.expect("pool");
    (0..4)
        .map(|_| {
            let pool = pool.clone();
            tokio::spawn(async move {
                while sqlx::query("SELECT count(*) FROM notes")
                    .execute(&pool)
                    .await
                    .is_ok()
                {}
            })
        })
        .collect()
}

async fn count_notes(databases: &SqliteTenantDatabases, tenant: Uuid) -> i64 {
    let pool = databases.pool(tenant).await.expect("pool");
    sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(&pool)
        .await
        .expect("count")
}

async fn write_note(databases: &SqliteTenantDatabases, tenant: Uuid) {
    let mut tx = databases.begin(tenant).await.expect("transaction");
    sqlx::query("INSERT INTO notes (tenant_id, body) VALUES (?1, 'note')")
        .bind(tenant.to_string())
        .execute(&mut *tx)
        .await
        .expect("insert");
    tx.commit().await.expect("commit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wipe_leaves_no_connection_open_and_the_next_workspace_intact() {
    for round in 0..100 {
        let directory = tempfile::tempdir().expect("dir");
        let databases = SqliteTenantDatabases::new(directory.path(), NOTES);
        let tenant = Uuid::now_v7();
        write_note(&databases, tenant).await;
        let busy = keep_busy(&databases, tenant).await;
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;

        databases.wipe(tenant).await.expect("wipe");
        assert_eq!(
            open_files_in(directory.path()),
            0,
            "round {round}: a connection to the wiped files is still open"
        );
        for task in busy {
            task.await.expect("busy task");
        }

        // The workspace starts again at the same path and keeps its data.
        databases.create(tenant).await.expect("made again");
        write_note(&databases, tenant).await;
        databases.close_all().await;
        assert_eq!(
            open_files_in(directory.path()),
            0,
            "round {round}: still open after close_all"
        );
        let reopened = SqliteTenantDatabases::new(directory.path(), NOTES);
        assert_eq!(count_notes(&reopened, tenant).await, 1, "round {round}");
        reopened.close_all().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wipe_finishes_while_a_connection_is_held() {
    let directory = tempfile::tempdir().expect("dir");
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES);
    let tenant = Uuid::now_v7();
    write_note(&databases, tenant).await;
    let pool = databases.pool(tenant).await.expect("pool");
    // One connection is held across the wipe, another sits idle.
    let held = pool.acquire().await.expect("held connection");
    count_notes(&databases, tenant).await;

    tokio::time::timeout(std::time::Duration::from_secs(30), databases.wipe(tenant))
        .await
        .expect("the wipe waited for the held connection forever")
        .expect("wipe");
    assert!(!databases.path_for(tenant).exists(), "the file survived");
    drop(held);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wipe_finishes_while_every_connection_is_in_use() {
    let directory = tempfile::tempdir().expect("dir");
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES);
    let tenant = Uuid::now_v7();
    // Every open connection is checked out, with none idle beside them.
    let open = databases.begin(tenant).await.expect("transaction");
    let pool = databases.pool(tenant).await.expect("pool");
    let mut held = Vec::new();
    while pool.num_idle() > 0 {
        held.push(pool.acquire().await.expect("connection"));
    }

    tokio::time::timeout(std::time::Duration::from_secs(30), databases.wipe(tenant))
        .await
        .expect("the wipe waited for the connections in use forever")
        .expect("wipe");
    assert!(!databases.path_for(tenant).exists(), "the file survived");
    drop((open, held));
}

/// A phone that locks makes the file unreadable moments later, so a
/// suspended workspace's file is closed before the call returns, even
/// while its connections are busy. The write-ahead log may stay behind
/// when a connection is closed in the middle of a query: it is a file on
/// disk that nothing holds open, and the next open reads it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_suspended_workspace_has_no_file_open_when_the_call_returns() {
    for round in 0..200 {
        let directory = tempfile::tempdir().expect("dir");
        let databases = SqliteTenantDatabases::new(directory.path(), NOTES);
        let tenant = Uuid::now_v7();
        write_note(&databases, tenant).await;
        let busy = keep_busy(&databases, tenant).await;
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;

        databases.suspend().await;
        assert_eq!(
            open_files_in(directory.path()),
            0,
            "round {round}: a connection to the suspended file is still open"
        );
        for task in busy {
            task.await.expect("busy task");
        }
        // What was written is there once the phone unlocks.
        databases.resume().await;
        assert_eq!(count_notes(&databases, tenant).await, 1, "round {round}");
        databases.close_all().await;
    }
}

/// A task stopped while it waits for a connection leaves the thread that
/// opens it running, and nothing waits for that thread: it can come to the
/// file after a wipe. It opens with the options of the pool, as here, and
/// must find nothing rather than make the file again.
#[tokio::test]
async fn a_connection_that_opens_after_a_wipe_makes_no_file() {
    let directory = tempfile::tempdir().expect("dir");
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES);
    let tenant = Uuid::now_v7();
    write_note(&databases, tenant).await;
    let late = databases
        .pool(tenant)
        .await
        .expect("pool")
        .connect_options();
    databases.wipe(tenant).await.expect("wipe");

    let opened = late.connect().await;
    assert!(!databases.path_for(tenant).exists(), "the file came back");
    assert!(opened.is_err());
}

/// Whoever still holds the databases after a wipe gets nothing from them,
/// and only making the workspace again starts it anew.
#[tokio::test]
async fn a_wiped_workspace_opens_only_once_it_is_made_again() {
    let directory = tempfile::tempdir().expect("dir");
    let databases = SqliteTenantDatabases::new(directory.path(), NOTES);
    let (tenant, other) = (Uuid::now_v7(), Uuid::now_v7());
    write_note(&databases, tenant).await;
    databases.wipe(tenant).await.expect("wipe");

    for _ in 0..2 {
        assert!(matches!(
            databases.pool(tenant).await,
            Err(SqliteStoreError::Missing)
        ));
        assert!(!databases.path_for(tenant).exists(), "the file came back");
    }
    write_note(&databases, other).await;

    databases.create(tenant).await.expect("made again");
    assert_eq!(count_notes(&databases, tenant).await, 0);
    write_note(&databases, tenant).await;
    assert_eq!(count_notes(&databases, tenant).await, 1);

    // And again after another wipe.
    databases.wipe(tenant).await.expect("wipe");
    assert!(databases.begin(tenant).await.is_err());
    assert!(!databases.path_for(tenant).exists(), "the file came back");
    databases.close_all().await;
}
