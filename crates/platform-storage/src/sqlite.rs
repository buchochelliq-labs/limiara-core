//! SQLite storage: one database file per workspace (ADR 0013).
//!
//! SQLite has no row-level security, so tenant isolation is physical: a
//! [`SqliteTenantDatabases`] opens only `<directory>/<tenant id>.sqlite` for a
//! workspace, and every tenant table still carries `tenant_id` and every
//! query still filters on it. Each file holds the kernel's tenant tables
//! (audit and outbox) and the tables of the native plugins linked into the
//! process, under each plugin's prefix. Write transactions start with
//! `BEGIN IMMEDIATE` so concurrent writers queue instead of failing on a
//! lock upgrade.

use crate::keys::DatabaseKeys;
use chrono::{DateTime, SecondsFormat, Utc};
use platform_audit::AuditEvent;
use platform_events::EventEnvelope;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use sqlx::{ConnectOptions, Sqlite, Transaction};
use std::collections::HashMap;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use uuid::Uuid;

/// One schema change applied to every workspace file. Statements are
/// separated by semicolons, which must not appear inside literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TenantMigration {
    /// `platform.core` or the plugin id that owns the change.
    pub owner: &'static str,
    /// Ordered identifier, unique per owner.
    pub id: &'static str,
    pub sql: &'static str,
}

/// Kernel tables every workspace file carries. Audit and outbox rows are
/// written in the same transaction as the domain change they describe.
pub const KERNEL_TENANT_MIGRATIONS: &[TenantMigration] = &[TenantMigration {
    owner: "platform.core",
    id: "0001_tenant_evidence",
    sql: r#"
CREATE TABLE audit_log (
  id TEXT NOT NULL,
  tenant_id TEXT NOT NULL,
  actor_id TEXT,
  correlation_id TEXT,
  causation_id TEXT,
  action TEXT NOT NULL,
  target TEXT NOT NULL,
  metadata TEXT NOT NULL CHECK (json_valid(metadata)),
  occurred_at TEXT NOT NULL,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX audit_log_tenant_time_idx ON audit_log (tenant_id, occurred_at);
CREATE TABLE outbox (
  id TEXT NOT NULL,
  tenant_id TEXT NOT NULL,
  event_type TEXT NOT NULL,
  envelope TEXT NOT NULL CHECK (json_valid(envelope)),
  created_at TEXT NOT NULL,
  published_at TEXT,
  PRIMARY KEY (tenant_id, id)
);
CREATE INDEX outbox_unpublished_idx ON outbox (published_at, created_at, id);
"#,
}];

const LEDGER: &str = r#"
CREATE TABLE IF NOT EXISTS migration_ledger (
  owner TEXT NOT NULL,
  id TEXT NOT NULL,
  checksum TEXT NOT NULL,
  applied_at TEXT NOT NULL,
  PRIMARY KEY (owner, id)
)"#;

#[derive(Debug, thiserror::Error)]
pub enum SqliteStoreError {
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("migration {owner}/{id} changed after it was applied")]
    MigrationDrift { owner: String, id: String },
    /// The workspace's key could not be had, or does not open its file.
    #[error("the workspace file cannot be opened with its key")]
    Key,
    /// The workspace's file is not there, and these databases only open
    /// files that exist ([`SqliteTenantDatabases::existing_only`]).
    #[error("the workspace file is missing")]
    Missing,
    /// The files are suspended ([`SqliteTenantDatabases::suspend`]): the
    /// device is locked and they cannot be read until it unlocks.
    #[error("the workspace files are closed while the device is locked")]
    Suspended,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Opens and migrates one database file per workspace, on first use.
pub struct SqliteTenantDatabases {
    directory: PathBuf,
    migrations: Vec<TenantMigration>,
    pools: Mutex<HashMap<Uuid, SqlitePool>>,
    keys: Option<Arc<dyn DatabaseKeys>>,
    /// Whether [`SqliteTenantDatabases::pool`] makes a missing file.
    create_missing: bool,
    /// Set by [`SqliteTenantDatabases::suspend`]; read and written only
    /// while holding `pools`.
    suspended: std::sync::atomic::AtomicBool,
}

impl SqliteTenantDatabases {
    /// `migrations` are the plugin migrations to apply after the kernel's,
    /// in order.
    pub fn new(directory: impl Into<PathBuf>, migrations: &[TenantMigration]) -> Self {
        let mut all = KERNEL_TENANT_MIGRATIONS.to_vec();
        all.extend_from_slice(migrations);
        Self {
            directory: directory.into(),
            migrations: all,
            pools: Mutex::new(HashMap::new()),
            keys: None,
            create_missing: true,
            suspended: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Opens only files that already exist: a missing one fails with
    /// [`SqliteStoreError::Missing`] rather than starting an empty
    /// database in its place. [`SqliteTenantDatabases::create`] makes one.
    pub fn existing_only(mut self) -> Self {
        self.create_missing = false;
        self
    }

    /// Encrypts every workspace file with SQLCipher, keyed by `keys`
    /// (ADR 0024, "Encryption at rest"). A file opened without its key, or
    /// with another, fails with [`SqliteStoreError::Key`].
    #[cfg(feature = "encryption")]
    pub fn with_keys(mut self, keys: Arc<dyn DatabaseKeys>) -> Self {
        self.keys = Some(keys);
        self
    }

    /// Deletes a workspace's file, with its write-ahead log, and destroys
    /// its key: what a device does when it signs out or is told to wipe.
    /// Connections are closed first; one a caller still holds is waited
    /// for only briefly, so a caller must not hold a connection or a
    /// transaction across a wipe.
    pub async fn wipe(&self, tenant_id: Uuid) -> Result<(), SqliteStoreError> {
        // Held until the key is gone, so no request reopens the file with
        // the old key while the wipe runs.
        let mut pools = self.pools.lock().await;
        if let Some(pool) = pools.remove(&tenant_id) {
            close_fully(&pool).await;
        }
        let path = self.path_for(tenant_id);
        // Every file is tried, and the key destroyed, even when a delete
        // fails: whatever is left of the file is unreadable without it.
        let mut failed = None;
        for suffix in ["", "-wal", "-shm"] {
            let mut file = path.clone().into_os_string();
            file.push(suffix);
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    failed.get_or_insert(error);
                }
            }
        }
        if let Some(keys) = &self.keys {
            keys.destroy(tenant_id)
                .await
                .map_err(|_| SqliteStoreError::Key)?;
        }
        if let Some(error) = failed {
            return Err(error.into());
        }
        drop(pools);
        Ok(())
    }

    /// Closes every workspace's file, waiting until no connection to any of
    /// them is left open. An app calls it before it exits, so no connection
    /// is still closing while the process tears down. A workspace used
    /// afterwards is opened again.
    pub async fn close_all(&self) {
        let mut pools = self.pools.lock().await;
        for (_, pool) in pools.drain() {
            close_fully(&pool).await;
        }
    }

    /// Closes every file, as [`close_all`](Self::close_all) does, and
    /// refuses to open any with [`SqliteStoreError::Suspended`] until
    /// [`resume`](Self::resume): what a device does when it locks and files
    /// under complete protection become unreadable, so no request reopens
    /// one in the moments before they do.
    pub async fn suspend(&self) {
        let mut pools = self.pools.lock().await;
        self.suspended
            .store(true, std::sync::atomic::Ordering::SeqCst);
        for (_, pool) in pools.drain() {
            close_fully(&pool).await;
        }
    }

    /// Opens files again on the next request, once the device unlocks.
    pub async fn resume(&self) {
        let _pools = self.pools.lock().await;
        self.suspended
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// The path of a workspace's file. Built from the parsed tenant id only,
    /// so no caller-supplied text reaches the file system.
    pub fn path_for(&self, tenant_id: Uuid) -> PathBuf {
        self.directory
            .join(format!("{}.sqlite", tenant_id.as_hyphenated()))
    }

    /// The migrated pool for one workspace.
    pub async fn pool(&self, tenant_id: Uuid) -> Result<SqlitePool, SqliteStoreError> {
        self.open(tenant_id, self.create_missing).await
    }

    /// Makes a workspace's file, or opens it if it is already there, and
    /// returns its migrated pool, whether or not these databases are
    /// [`existing_only`](SqliteTenantDatabases::existing_only).
    pub async fn create(&self, tenant_id: Uuid) -> Result<SqlitePool, SqliteStoreError> {
        self.open(tenant_id, true).await
    }

    async fn open(&self, tenant_id: Uuid, create: bool) -> Result<SqlitePool, SqliteStoreError> {
        let mut pools = self.pools.lock().await;
        if let Some(pool) = pools.get(&tenant_id) {
            return Ok(pool.clone());
        }
        // Checked while holding the pools, which `suspend` holds too.
        if self.suspended.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SqliteStoreError::Suspended);
        }
        let path = self.path_for(tenant_id);
        // Checked while holding the pools, which a wipe holds too.
        if !create && !path.is_file() {
            return Err(SqliteStoreError::Missing);
        }
        std::fs::create_dir_all(&self.directory).map_err(sqlx::Error::Io)?;
        let mut options = SqliteConnectOptions::from_str("sqlite://")?
            .filename(path)
            .create_if_missing(create)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            // Negative: a size in KiB rather than in pages.
            .pragma("cache_size", format!("-{PAGE_CACHE_KIB}"));
        if let Some(keys) = &self.keys {
            let key = keys
                .key(tenant_id)
                .await
                .map_err(|_| SqliteStoreError::Key)?;
            // sqlx sends `key` before every other pragma on each connection,
            // as SQLCipher requires. It runs pragmas through its executor,
            // whose statement and slow-statement logs carry the SQL text, so
            // both are off: the key must never reach a log.
            options = options
                .pragma("key", key.sqlcipher_literal())
                .disable_statement_logging();
        }
        // Writes take the file's lock (`BEGIN IMMEDIATE`), so more
        // connections add little; each keeps up to `PAGE_CACHE_KIB` of
        // decrypted pages, and one left idle closes, freeing its cache.
        let pool = match SqlitePoolOptions::new()
            .max_connections(MAX_CONNECTIONS)
            .idle_timeout(IDLE_TIMEOUT)
            .connect_with(options)
            .await
        {
            Ok(pool) => pool,
            // A wrong key fails the first pragma that reads the file.
            Err(_) if self.keys.is_some() => return Err(SqliteStoreError::Key),
            Err(error) => return Err(error.into()),
        };
        if self.keys.is_some() {
            if let Err(error) = sqlx::query("SELECT count(*) FROM sqlite_master")
                .execute(&pool)
                .await
            {
                close_fully(&pool).await;
                return match error {
                    sqlx::Error::Database(_) => Err(SqliteStoreError::Key),
                    other => Err(other.into()),
                };
            }
        }
        self.migrate(&pool).await?;
        pools.insert(tenant_id, pool.clone());
        Ok(pool)
    }

    /// A write transaction on a workspace's file.
    pub async fn begin(
        &self,
        tenant_id: Uuid,
    ) -> Result<Transaction<'static, Sqlite>, SqliteStoreError> {
        Ok(self
            .pool(tenant_id)
            .await?
            .begin_with("BEGIN IMMEDIATE")
            .await?)
    }

    async fn migrate(&self, pool: &SqlitePool) -> Result<(), SqliteStoreError> {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(LEDGER).execute(&mut *tx).await?;
        for migration in &self.migrations {
            let checksum = format!("{:x}", Sha256::digest(migration.sql.as_bytes()));
            let recorded: Option<String> = sqlx::query_scalar(
                "SELECT checksum FROM migration_ledger WHERE owner = ?1 AND id = ?2",
            )
            .bind(migration.owner)
            .bind(migration.id)
            .fetch_optional(&mut *tx)
            .await?;
            match recorded {
                Some(recorded) if recorded == checksum => continue,
                Some(_) => {
                    return Err(SqliteStoreError::MigrationDrift {
                        owner: migration.owner.into(),
                        id: migration.id.into(),
                    })
                }
                None => {}
            }
            // Statements run one at a time; migrations keep semicolons out
            // of literals so splitting on them is exact.
            for statement in migration
                .sql
                .split(';')
                .map(str::trim)
                .filter(|statement| !statement.is_empty())
            {
                sqlx::query(statement).execute(&mut *tx).await?;
            }
            sqlx::query(
                "INSERT INTO migration_ledger (owner, id, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
            )
            .bind(migration.owner)
            .bind(migration.id)
            .bind(checksum)
            .bind(timestamp(Utc::now()))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// How long [`close_fully`] waits for connections still in use.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Each connection's page cache, in KiB. SQLite's default is 2 MiB; on an
/// encrypted file every page that leaves the cache is decrypted again when
/// read, so a search or a sorted query over 10,000 records spent most of
/// its time decrypting the same pages (#313). The cache fills only as
/// pages are read.
const PAGE_CACHE_KIB: i64 = 8 * 1024;

/// Connections open on one workspace's file at most; with
/// [`PAGE_CACHE_KIB`] this bounds its page cache to 32 MiB.
const MAX_CONNECTIONS: u32 = 4;

/// How long a connection left unused stays open, keeping its cache.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Closes a pool and returns once none of its connections is open, or once
/// [`CLOSE_WAIT`] has passed with connections still in use.
///
/// sqlx 0.8's `Pool::close` can return while connections are still open:
/// a connection on its way back to the pool when the close starts is put
/// among the idle ones after the close has already emptied them, and is
/// closed only when the last handle to the pool is dropped, on its own
/// thread; and each idle connection it closes frees a slot twice, so a
/// later close no longer waits for connections still in use. Closing again
/// until the pool counts no connection closes the idle ones too. A
/// connection held elsewhere is closed when its holder gives it back; it is
/// not waited for past the limit, so a wipe still deletes the files and
/// destroys the key. Such a connection can still read the deleted file
/// until then, from inside this process, and when it closes SQLite may
/// delete the `-wal` and `-shm` files at the same path, which by then may
/// belong to a workspace created again after the wipe. sqlx 0.9 closes a
/// pool in one call (docs/roadmap/README.md).
async fn close_fully(pool: &SqlitePool) {
    let deadline = tokio::time::Instant::now() + CLOSE_WAIT;
    // `close` itself waits for every connection in use, so each call is
    // bounded by what is left of the limit.
    if tokio::time::timeout_at(deadline, pool.close())
        .await
        .is_err()
    {
        return;
    }
    while pool.size() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
        if tokio::time::timeout_at(deadline, pool.close())
            .await
            .is_err()
        {
            return;
        }
    }
}

/// Timestamps are stored as fixed-width UTC text so text order is time order.
pub fn timestamp(value: DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Micros, true)
}

pub fn parse_timestamp(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
}

/// Appends audit evidence in a caller-owned workspace transaction.
pub async fn append_audit(
    tx: &mut Transaction<'_, Sqlite>,
    event: &AuditEvent,
) -> Result<(), sqlx::Error> {
    let tenant_id = event
        .tenant_id
        .ok_or_else(|| sqlx::Error::Protocol("workspace audit evidence needs a tenant".into()))?;
    sqlx::query(
        r#"
        INSERT INTO audit_log (
          id, tenant_id, actor_id, correlation_id, causation_id,
          action, target, metadata, occurred_at
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(event.id.to_string())
    .bind(tenant_id.to_string())
    .bind(event.actor_id.map(|id| id.to_string()))
    .bind(event.correlation_id.map(|id| id.to_string()))
    .bind(event.causation_id.map(|id| id.to_string()))
    .bind(&event.action)
    .bind(&event.target)
    .bind(event.metadata.to_string())
    .bind(timestamp(event.occurred_at))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Appends an outbox event in a caller-owned workspace transaction.
pub async fn append_outbox(
    tx: &mut Transaction<'_, Sqlite>,
    event: &EventEnvelope,
) -> Result<(), sqlx::Error> {
    event
        .publication_bytes()
        .map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    let envelope =
        serde_json::to_string(event).map_err(|error| sqlx::Error::Encode(Box::new(error)))?;
    sqlx::query(
        "INSERT INTO outbox (id, tenant_id, event_type, envelope, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(event.id.to_string())
    .bind(event.tenant_id.to_string())
    .bind(&event.event_type)
    .bind(envelope)
    .bind(timestamp(event.occurred_at))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDGETS: TenantMigration = TenantMigration {
        owner: "example.widgets",
        id: "0001_widgets",
        sql: "CREATE TABLE p_widgets (tenant_id TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (tenant_id, id));",
    };

    #[tokio::test]
    async fn each_workspace_gets_its_own_migrated_file() {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = SqliteTenantDatabases::new(directory.path(), &[WIDGETS]);
        let first = Uuid::now_v7();
        let second = Uuid::now_v7();
        let mut tx = databases.begin(first).await.expect("first");
        sqlx::query("INSERT INTO p_widgets (tenant_id, id) VALUES (?1, 'w1')")
            .bind(first.to_string())
            .execute(&mut *tx)
            .await
            .expect("insert");
        tx.commit().await.expect("commit");
        assert!(databases.path_for(first).exists());

        let pool = databases.pool(second).await.expect("second");
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM p_widgets")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(rows, 0, "another workspace's file holds none of its rows");
        let ledger: i64 = sqlx::query_scalar("SELECT count(*) FROM migration_ledger")
            .fetch_one(&pool)
            .await
            .expect("ledger");
        assert_eq!(ledger, 2);
    }

    #[tokio::test]
    async fn every_connection_keeps_a_larger_page_cache() {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = SqliteTenantDatabases::new(directory.path(), &[WIDGETS]);
        let pool = databases.create(Uuid::now_v7()).await.expect("create");
        let mut connections = Vec::new();
        for _ in 0..2 {
            let mut connection = pool.acquire().await.expect("connection");
            let size: i64 = sqlx::query_scalar("PRAGMA cache_size")
                .fetch_one(&mut *connection)
                .await
                .expect("cache size");
            assert_eq!(size, -PAGE_CACHE_KIB);
            connections.push(connection);
        }
    }

    #[tokio::test]
    async fn changed_migrations_are_refused() {
        let directory = tempfile::tempdir().expect("temp dir");
        let tenant = Uuid::now_v7();
        SqliteTenantDatabases::new(directory.path(), &[WIDGETS])
            .pool(tenant)
            .await
            .expect("first run");
        let changed = TenantMigration {
            sql: "CREATE TABLE p_widgets (id TEXT);",
            ..WIDGETS
        };
        let error = SqliteTenantDatabases::new(directory.path(), &[changed])
            .pool(tenant)
            .await
            .expect_err("drift");
        assert!(matches!(error, SqliteStoreError::MigrationDrift { .. }));
    }

    #[tokio::test]
    async fn evidence_is_written_in_the_callers_transaction() {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = SqliteTenantDatabases::new(directory.path(), &[]);
        let tenant = Uuid::now_v7();
        let mut tx = databases.begin(tenant).await.expect("begin");
        append_audit(
            &mut tx,
            &AuditEvent::new(
                Some(tenant),
                None,
                "test.done",
                "thing:1",
                serde_json::json!({}),
            ),
        )
        .await
        .expect("audit");
        tx.rollback().await.expect("rollback");
        let pool = databases.pool(tenant).await.expect("pool");
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
            .fetch_one(&pool)
            .await
            .expect("count");
        assert_eq!(rows, 0, "rolled back with the transaction");
    }

    #[test]
    fn timestamps_sort_as_text() {
        let earlier = Utc::now();
        let later = earlier + chrono::Duration::milliseconds(5);
        assert!(timestamp(earlier) < timestamp(later));
        assert_eq!(
            parse_timestamp(&timestamp(earlier)).map(timestamp),
            Some(timestamp(earlier))
        );
    }
}
