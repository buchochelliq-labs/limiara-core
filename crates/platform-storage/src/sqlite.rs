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

use crate::files::DiskFiles;
#[cfg(feature = "encryption")]
use crate::keys::DatabaseKey;
use crate::keys::DatabaseKeys;
use chrono::{DateTime, SecondsFormat, Utc};
use platform_audit::AuditEvent;
use platform_events::EventEnvelope;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions};
use sqlx::{ConnectOptions, Sqlite, Transaction};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::Instrument;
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
    /// files that exist ([`SqliteTenantDatabases::existing_only`]), or they
    /// wiped the workspace ([`SqliteTenantDatabases::wipe`]).
    #[error("the workspace file is missing")]
    Missing,
    /// The files are suspended ([`SqliteTenantDatabases::suspend`]): the
    /// device is locked and they cannot be read until it unlocks.
    #[error("the workspace files are closed while the device is locked")]
    Suspended,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A copy to restore is not one, or its key does not open it: one
    /// answer for both, so a wrong key reveals nothing about the file.
    #[error("the file is not a backup this key opens")]
    NotACopy,
    /// A copy holds a migration these databases do not know: a newer app
    /// made it.
    #[error("the backup was made by a newer version of the app")]
    NewerCopy,
    /// The file a copy would be written to, or restored into, is already
    /// there.
    #[error("the file is already there")]
    Exists,
    /// A table to empty in copies is not a plain table name (lowercase
    /// letters and underscores), so no copy is made.
    #[error("{0:?} is not a table name")]
    NotATableName(String),
    /// A copy's path is not valid Unicode, which SQLite's `ATTACH` needs.
    #[error("the path is not valid Unicode")]
    NotUnicodePath,
    /// A copy's path names no file.
    #[error("the path names no file")]
    NotAFilePath,
    /// A copy that empties tables did not take `auto_vacuum = FULL`, or
    /// still has free pages once written, so it could hold freed pages of
    /// the emptied tables: no copy is made.
    #[error("the copy could not be made without free pages")]
    CopyNotCompact,
    /// The workspace holds sealed files, which a copy of its database does
    /// not carry ([`SqliteTenantDatabases::with_file_keys_in`]).
    #[error("the workspace's files are not part of the copy")]
    FilesNotCopied,
}

/// What opening a workspace does when its file is not there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Absent {
    Refuse,
    /// Makes it, unless the workspace was wiped.
    Make,
    /// Makes it, also after a wipe.
    MakeAnew,
}

/// The databases that are open.
type Pools = HashMap<Uuid, SqlitePool>;

/// How often a workspace's file has begun to be opened or restored in this
/// process, by any databases. Held while its key is destroyed.
type Starts = Arc<Mutex<u64>>;

/// The [`Starts`] of the file at `path`. Shared by all databases of the
/// process: signing in again opens a workspace through new ones, while the
/// old ones may still be opening it.
fn starts_of(path: &Path) -> Starts {
    static ALL: LazyLock<std::sync::Mutex<HashMap<PathBuf, Starts>>> =
        LazyLock::new(Default::default);
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    all.entry(path.to_owned()).or_default().clone()
}

/// Opens and migrates one database file per workspace, on first use.
pub struct SqliteTenantDatabases {
    directory: PathBuf,
    migrations: Vec<TenantMigration>,
    pools: Arc<Mutex<Pools>>,
    keys: Option<Arc<dyn DatabaseKeys>>,
    /// Whether [`SqliteTenantDatabases::pool`] makes a missing file.
    create_missing: bool,
    /// The workspaces wiped here and not made again since
    /// ([`SqliteTenantDatabases::wipe`]). Held while a file is made, so none
    /// is made between a wipe's mark and its deletion.
    wiped: Arc<std::sync::Mutex<HashSet<Uuid>>>,
    /// Set by [`SqliteTenantDatabases::suspend`] without waiting for
    /// `pools`, so whoever holds them checks it again before handing one out.
    suspended: Arc<AtomicBool>,
    /// Tables emptied in every copy [`export_copy`](Self::export_copy)
    /// makes ([`SqliteTenantDatabases::clearing_in_copies`]).
    cleared_in_copies: &'static [&'static str],
    /// The sealed files beside the databases (ADR 0055 §3).
    files: DiskFiles,
    /// The table that keeps their keys
    /// ([`SqliteTenantDatabases::with_file_keys_in`]).
    file_keys: Option<&'static str>,
    /// Held through each [`suspend`](SqliteTenantDatabases::suspend) and
    /// [`resume`](SqliteTenantDatabases::resume), so they take effect in the
    /// order they were asked for.
    locking: Mutex<()>,
    /// What a close or a lock, and a wipe, may take in all
    /// ([`SqliteTenantDatabases::waiting_at_most`]).
    closing_wait: Duration,
    wiping_wait: Duration,
    /// Tables emptied in every file [`import_copy`](Self::import_copy)
    /// makes ([`SqliteTenantDatabases::clearing_in_restored`]).
    #[cfg_attr(not(feature = "encryption"), allow(dead_code))]
    cleared_in_restored: &'static [&'static str],
}

impl SqliteTenantDatabases {
    /// `migrations` are the plugin migrations to apply after the kernel's,
    /// in order.
    pub fn new(directory: impl Into<PathBuf>, migrations: &[TenantMigration]) -> Self {
        // SQLCipher's OpenSSL would otherwise register a handler that frees
        // its state when the process exits, while connections may still be
        // closing on other threads and using it: a double free at exit
        // (#308). OpenSSL keeps the choice its first initialisation makes,
        // so it is made here, before any connection opens.
        #[cfg(feature = "encryption")]
        openssl_sys::init();
        let mut all = KERNEL_TENANT_MIGRATIONS.to_vec();
        all.extend_from_slice(migrations);
        let directory = directory.into();
        Self {
            files: DiskFiles::new(directory.clone()),
            file_keys: None,
            locking: Mutex::new(()),
            closing_wait: CLOSE_WAIT,
            wiping_wait: WIPE_WAIT,
            directory,
            migrations: all,
            pools: Arc::default(),
            keys: None,
            create_missing: true,
            wiped: Arc::default(),
            suspended: Arc::default(),
            cleared_in_copies: &[],
            cleared_in_restored: &[],
        }
    }

    /// Empties `tables` in every copy [`export_copy`](Self::export_copy)
    /// makes, with secure deletion, before the copy is finished: data that
    /// belongs to the workspace's file only and never to a backup. A table
    /// a file does not have is passed over. The names are the caller's
    /// constants and must be plain SQL identifiers; any other is refused
    /// when a copy is made.
    pub fn clearing_in_copies(mut self, tables: &'static [&'static str]) -> Self {
        self.cleared_in_copies = tables;
        self
    }

    /// Refuses to copy a workspace that holds files: `table` keeps their
    /// keys, in a column `sealing_key`. Until a backup carries the files
    /// too, a copy without them would lose them silently (ADR 0055,
    /// "Slices"). The name is checked as
    /// [`clearing_in_copies`](Self::clearing_in_copies) checks its own.
    pub fn with_file_keys_in(mut self, table: &'static str) -> Self {
        self.file_keys = Some(table);
        self
    }

    /// How long [`suspend`](Self::suspend) and
    /// [`close_all`](Self::close_all), and a [`wipe`](Self::wipe), take at
    /// most for those still using a workspace. For tests only, and so not in
    /// the documentation: the limits a device needs are the defaults.
    #[doc(hidden)]
    pub fn waiting_at_most(mut self, closing: Duration, wiping: Duration) -> Self {
        self.closing_wait = closing;
        self.wiping_wait = wiping;
        self
    }

    /// The sealed files beside the databases. A wipe deletes a workspace's
    /// with its database, and [`suspend`](Self::suspend) closes them.
    ///
    /// A caller inside a workspace's gate must not close, suspend or wipe:
    /// those wait for it. The gate comes before the lock over the open
    /// databases, so a caller enters it before it opens a transaction.
    pub fn files(&self) -> &DiskFiles {
        &self.files
    }

    /// Empties `tables` in every file [`import_copy`](Self::import_copy)
    /// restores, in the transaction that writes it, so before the workspace
    /// is first opened: data about the device the copy was made on, which
    /// the restored workspace starts without. A table the copy does not have
    /// is passed over. The names are the caller's constants, checked as
    /// [`clearing_in_copies`](Self::clearing_in_copies) checks them; any
    /// other refuses the restore.
    pub fn clearing_in_restored(mut self, tables: &'static [&'static str]) -> Self {
        self.cleared_in_restored = tables;
        self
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

    /// Deletes a workspace's file, with its write-ahead log, and its folder
    /// of sealed files, and destroys its key: what a device does when it
    /// signs out or is told to wipe.
    /// Connections are closed first; one a caller still holds is waited
    /// for only briefly, so a caller must not hold a connection or a
    /// transaction across a wipe.
    ///
    /// Every wait shares one limit, and past it the wipe goes on: also when
    /// another workspace is still being opened or wiped, and the open
    /// databases cannot be had. This one's is then deleted while open, and
    /// closed before anyone who asks later gets a database.
    ///
    /// From then on these databases answer [`SqliteStoreError::Missing`] for
    /// the workspace: whoever still holds them cannot bring it back. Only
    /// [`create`](Self::create) and `import_copy` start it again, and other
    /// databases over the same directory are not affected.
    pub async fn wipe(&self, tenant_id: Uuid) -> Result<(), SqliteStoreError> {
        // Whoever is saving, reading or erasing a file finishes first, and
        // nobody else starts until the folder is gone.
        let (gates, end) = deadlines(self.wiping_wait);
        let _alone = self.files.alone(tenant_id, gates).await;
        // Held until the key is gone, so no request reopens the file with
        // the old key while the wipe runs.
        let mut turn = Box::pin(self.pools.clone().lock_owned());
        let pools = tokio::time::timeout_at(end, &mut turn).await.ok();
        let Some(mut pools) = pools else {
            tracing::warn!("a workspace is wiped while another is being opened or wiped");
            let wiped = self.delete(tenant_id).await;
            // Only closed, not deleted again: a restore may have put a new
            // file there. The turn is kept, so whoever asks from now on
            // comes after it. Not if the workspace was made again before
            // that: whoever did closed this one.
            let marks = self.wiped.clone();
            tokio::spawn(async move {
                let mut pools = turn.await;
                if marked(&marks).contains(&tenant_id) {
                    close_one(&mut pools, tenant_id, after(CLOSE_WAIT)).await;
                }
            });
            return wiped;
        };
        close_one(&mut pools, tenant_id, end.min(after(CLOSE_WAIT))).await;
        let wiped = self.delete(tenant_id).await;
        drop(pools);
        wiped
    }

    /// Deletes a workspace's file, its logs and its folder of sealed files,
    /// and destroys its key.
    async fn delete(&self, tenant_id: Uuid) -> Result<(), SqliteStoreError> {
        self.wiped().insert(tenant_id);
        let path = self.path_for(tenant_id);
        // Every file is tried, and the key destroyed, even when a delete
        // fails: whatever is left of the file is unreadable without it.
        let mut failed = None;
        // A restore that was cut short leaves a rollback journal.
        for suffix in ["", "-wal", "-shm", "-journal"] {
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
        // After the database: a folder without one is what a wipe that was
        // cut short leaves, and the next launch deletes it.
        if let Err(error) = self.files.delete_folder(tenant_id) {
            failed.get_or_insert(error);
        }
        if let Some(keys) = &self.keys {
            // Whoever starts the workspace again waits, and is given a new
            // key rather than the one destroyed here. Only others that
            // destroy the same key hold this for long. A keystore that keeps
            // one of them longer than the limit does not hold up this wipe,
            // which then destroys the key without it. From then on it does
            // not keep a new start waiting, so one made before this ends
            // could lose its new key. The app starts a workspace again only
            // once the wipe it asked for has answered.
            let starts = starts_of(&path);
            let _starts = tokio::time::timeout(CLOSE_WAIT, starts.lock()).await;
            keys.destroy(tenant_id)
                .await
                .map_err(|_| SqliteStoreError::Key)?;
        }
        if let Some(error) = failed {
            return Err(error.into());
        }
        Ok(())
    }

    /// Closes every workspace's file, waiting until no connection to any of
    /// them is left open. An app calls it before it exits, so no connection
    /// is still closing while the process tears down. A workspace used
    /// afterwards is opened again.
    /// Whoever is saving or reading a file finishes first. The wait for
    /// them and for the connections has one limit in all, past which the
    /// close goes on.
    pub async fn close_all(&self) {
        let (gates, end) = deadlines(self.closing_wait);
        let _alone = self.files.all_alone(gates).await;
        match tokio::time::timeout_at(end, self.pools.lock()).await {
            Ok(mut pools) => close_each(&mut pools, end).await,
            Err(_) => tracing::warn!("databases are left open while one is being opened"),
        }
    }

    /// Closes every file, as [`close_all`](Self::close_all) does, and
    /// refuses to open any with [`SqliteStoreError::Suspended`] until
    /// [`resume`](Self::resume): what a device does when it locks and files
    /// under complete protection become unreadable, so no request reopens
    /// one in the moments before they do.
    ///
    /// From the start nobody new gets a database or a sealed file. What is
    /// under way with a connection or a file it already has may finish, for
    /// as long as the one limit lasts: the device does not wait longer
    /// before it makes the files unreadable. Past the limit, a database left
    /// open behind another's opening or wipe is closed as soon as that ends,
    /// unless [`resume`](Self::resume) came first.
    pub async fn suspend(&self) {
        let _order = self.locking.lock().await;
        self.suspended.store(true, Ordering::SeqCst);
        self.files.suspend();
        let end = after(self.closing_wait);
        // Its own task, which outlasts the limit: whoever opens or wipes a
        // workspace holds the pools meanwhile, and may end in any way.
        let (pools, suspended) = (self.pools.clone(), self.suspended.clone());
        let wait = self.closing_wait;
        let closing = tokio::spawn(async move {
            let mut pools = pools.lock().await;
            // The device may have unlocked by now.
            if suspended.load(Ordering::SeqCst) {
                close_each(&mut pools, after(wait)).await;
            }
        });
        // Together, since nobody inside a gate can open a database any more.
        let (_, closed) = tokio::join!(
            self.files.all_alone(end),
            tokio::time::timeout_at(end, closing)
        );
        if closed.is_err() {
            tracing::warn!("the device locks while a database is still in use");
        }
    }

    /// Opens files again on the next request, once the device unlocks. A
    /// [`suspend`](Self::suspend) under way ends first.
    pub async fn resume(&self) {
        let _order = self.locking.lock().await;
        self.suspended.store(false, Ordering::SeqCst);
        self.files.resume();
    }

    /// The path of a workspace's file. Built from the parsed tenant id only,
    /// so no caller-supplied text reaches the file system.
    pub fn path_for(&self, tenant_id: Uuid) -> PathBuf {
        self.directory
            .join(format!("{}.sqlite", tenant_id.as_hyphenated()))
    }

    /// Whether there is nothing of a workspace's database: no file, or an
    /// empty one, and nothing in its logs.
    pub fn holds_nothing(&self, tenant_id: Uuid) -> bool {
        holds_nothing(&self.path_for(tenant_id))
    }

    /// Whether a workspace's file, opened with its key, holds any table once
    /// what was never committed is rolled back. Nothing is made, migrated or
    /// kept open. A file its key does not open is [`SqliteStoreError::Key`].
    #[cfg(feature = "encryption")]
    pub async fn holds_tables(&self, tenant_id: Uuid) -> Result<bool, SqliteStoreError> {
        // Held throughout, so nobody opens or wipes the file meanwhile.
        let _pools = self.pools.lock().await;
        if self.suspended.load(Ordering::SeqCst) {
            return Err(SqliteStoreError::Suspended);
        }
        let path = self.path_for(tenant_id);
        if !path.is_file() {
            return Err(SqliteStoreError::Missing);
        }
        let keys = self.keys.as_ref().ok_or(SqliteStoreError::Key)?;
        let key = keys
            .key(tenant_id)
            .await
            .map_err(|_| SqliteStoreError::Key)?;
        // For writing, or SQLite could not roll an old journal back.
        let mut file = SqliteConnectOptions::from_str("sqlite://")?
            .filename(path)
            .pragma("key", sqlcipher_key(&key))
            .disable_statement_logging()
            .connect()
            .await
            .map_err(|_| SqliteStoreError::Key)?;
        let held = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\')",
        )
        .fetch_one(&mut file)
        .await;
        let _ = sqlx::Connection::close(file).await;
        held.map_err(|_| SqliteStoreError::Key)
    }

    /// Copies a workspace's file to `destination`, encrypted with `key`
    /// rather than the workspace's own, with a `backup_manifest` table
    /// holding `manifest` (ADR 0024, "Export to Files and backup to a
    /// folder"). The copy is made in one read transaction, so it is
    /// consistent while the workspace stays in use. `destination` must not
    /// exist; a copy that fails is removed.
    ///
    /// The caller gives an absolute path in a directory private to this
    /// export (the app makes a fresh one each time): the check that
    /// `destination` is free and the rename into it are not atomic, and
    /// two exports to one destination at once are not supported.
    #[cfg(feature = "encryption")]
    pub async fn export_copy(
        &self,
        tenant_id: Uuid,
        destination: &std::path::Path,
        key: &DatabaseKey,
        manifest: &str,
    ) -> Result<(), SqliteStoreError> {
        self.export_copy_and(
            tenant_id,
            destination,
            key,
            manifest,
            std::future::ready(()),
        )
        .await
    }

    /// [`export_copy`](Self::export_copy), running `copied` once the copy
    /// has read the workspace, for the test that saves a file just then.
    #[cfg(feature = "encryption")]
    async fn export_copy_and(
        &self,
        tenant_id: Uuid,
        destination: &std::path::Path,
        key: &DatabaseKey,
        manifest: &str,
        copied: impl std::future::Future<Output = ()>,
    ) -> Result<(), SqliteStoreError> {
        if self.keys.is_none() {
            return Err(SqliteStoreError::Key);
        }
        plain_table_names(self.cleared_in_copies)?;
        plain_table_names(self.file_keys.as_slice())?;
        let file_name = destination
            .file_name()
            .ok_or(SqliteStoreError::NotAFilePath)?
            .to_str()
            .ok_or(SqliteStoreError::NotUnicodePath)?;
        if destination.to_str().is_none() {
            return Err(SqliteStoreError::NotUnicodePath);
        }
        if destination.exists() {
            return Err(SqliteStoreError::Exists);
        }
        let pool = self.pool(tenant_id).await?;
        // Written under a hidden name beside the destination and renamed
        // once complete, so a crash never leaves a complete-looking copy at
        // its name. The app exports into a fresh directory each time and
        // empties its scratch at start, which is what removes a temporary
        // file a crash left; removing one under the same name here is only
        // a defence.
        let partial = destination.with_file_name(format!(".{file_name}.partial"));
        remove_with_logs(&partial);
        // Made here, empty, which SQLite reads as an empty database: the
        // pool's connections may not create files (an
        // [`existing_only`](Self::existing_only) pool, or one reopened
        // after a restart), and an attached file opens with their flags.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
        {
            Ok(_) => {}
            // Something that is not a file (a directory, say) holds the
            // temporary name: an I/O failure, not the destination's.
            Err(error) => return Err(error.into()),
        }
        let mut connection = match pool.acquire().await {
            Ok(connection) => connection,
            Err(error) => {
                remove_with_logs(&partial);
                return Err(error.into());
            }
        };
        // Never returned to the pool: whatever happens, no connection is
        // left with the copy attached.
        connection.close_on_drop();
        let result = copy_into(
            &mut connection,
            &partial,
            key,
            "copy",
            Finish::AddManifest {
                manifest,
                cleared: self.cleared_in_copies,
                file_keys: self.file_keys,
            },
        )
        .await;
        copied.await;
        // The copy holds no file's key ([`copy_into`]). One saved since it
        // was read is not in it, and restoring it would be sound. It is
        // refused all the same: until a backup carries files, none is
        // reported as made of a workspace that has one by then.
        let result =
            match (result, self.file_keys) {
                (Ok(()), Some(table)) => holds_files(&mut connection, "main", table)
                    .await
                    .and_then(|holds| match holds {
                        true => Err(SqliteStoreError::FilesNotCopied),
                        false => Ok(()),
                    }),
                (result, _) => result,
            };
        drop(connection);
        let result = result.and_then(|()| {
            sync_file(&partial)?;
            // Checked again: rename would replace a file made meanwhile.
            if destination.exists() {
                return Err(SqliteStoreError::Exists);
            }
            std::fs::rename(&partial, destination)?;
            // The copy is complete at its name now, so it is kept whatever
            // follows: making the rename durable is best effort, where a
            // directory can be flushed (Windows cannot open one for that).
            #[cfg(not(windows))]
            sync_directory_of(destination);
            Ok(())
        });
        if result.is_err() {
            remove_with_logs(&partial);
        }
        result
    }

    /// Makes a workspace's file from a copy that [`export_copy`]
    /// (Self::export_copy) made with `key`, under the workspace's own key,
    /// and opens it, applying the migrations the copy lacks. Returns the
    /// copy's manifest. Refuses a copy holding a migration these databases
    /// do not know, and a workspace whose file is already there, unless it
    /// is empty, as an opening that was cut short leaves it; on any failure
    /// the new file and its key are gone.
    #[cfg(feature = "encryption")]
    pub async fn import_copy(
        &self,
        tenant_id: Uuid,
        source: &std::path::Path,
        key: &DatabaseKey,
    ) -> Result<String, SqliteStoreError> {
        let Some(keys) = &self.keys else {
            return Err(SqliteStoreError::Key);
        };
        plain_table_names(self.cleared_in_restored)?;
        let destination = self.path_for(tenant_id);
        {
            // Nobody is making the file meanwhile.
            let _pools = self.pools.lock().await;
            if !holds_nothing(&destination) {
                return Err(SqliteStoreError::Exists);
            }
        }
        if !source.is_file() {
            return Err(SqliteStoreError::NotACopy);
        }
        // Allowed to create files only so the restored file can be
        // attached and made; the copy itself is there.
        let mut copy = SqliteConnectOptions::from_str("sqlite://")?
            .filename(source)
            .create_if_missing(true)
            .pragma("key", sqlcipher_key(key))
            .disable_statement_logging()
            .connect()
            .await
            .map_err(|_| SqliteStoreError::NotACopy)?;
        let manifest = match read_copy(&mut copy, &self.migrations).await {
            Ok(manifest) => manifest,
            Err(error) => {
                let _ = sqlx::Connection::close(copy).await;
                return Err(error);
            }
        };
        self.starts(tenant_id).await;
        let own = match keys.key(tenant_id).await {
            Ok(own) => own,
            Err(_) => {
                let _ = sqlx::Connection::close(copy).await;
                return Err(SqliteStoreError::Key);
            }
        };
        std::fs::create_dir_all(&self.directory)?;
        let copied = copy_into(
            &mut copy,
            &destination,
            &own,
            "restored",
            Finish::DropManifest {
                cleared: self.cleared_in_restored,
            },
        )
        .await;
        let _ = sqlx::Connection::close(copy).await;
        let opened = match copied {
            Ok(()) => {
                // Restored after a wipe, the workspace starts again.
                self.start_again(&mut *self.pools.lock().await, tenant_id)
                    .await;
                self.open(tenant_id, Absent::Refuse).await.map(|_| ())
            }
            Err(error) => Err(error),
        };
        if let Err(error) = opened {
            let _ = self.wipe(tenant_id).await;
            return Err(error);
        }
        Ok(manifest)
    }

    /// The manifest of the copy at `source`, read with `key`, so the
    /// caller learns which workspace it holds before restoring it. The copy
    /// is opened read-only and checked as [`import_copy`]
    /// (Self::import_copy) checks it: a wrong key and a file that is not a
    /// copy are both [`SqliteStoreError::NotACopy`], and a copy from a newer
    /// app is [`SqliteStoreError::NewerCopy`].
    #[cfg(feature = "encryption")]
    pub async fn read_copy_manifest(
        &self,
        source: &std::path::Path,
        key: &DatabaseKey,
    ) -> Result<String, SqliteStoreError> {
        if !source.is_file() {
            return Err(SqliteStoreError::NotACopy);
        }
        let mut copy = SqliteConnectOptions::from_str("sqlite://")?
            .filename(source)
            .read_only(true)
            .pragma("key", sqlcipher_key(key))
            .disable_statement_logging()
            .connect()
            .await
            .map_err(|_| SqliteStoreError::NotACopy)?;
        let manifest = read_copy(&mut copy, &self.migrations).await;
        let _ = sqlx::Connection::close(copy).await;
        manifest
    }

    /// The migrated pool for one workspace. One wiped here is
    /// [`SqliteStoreError::Missing`] until it is made again
    /// ([`wipe`](Self::wipe)).
    pub async fn pool(&self, tenant_id: Uuid) -> Result<SqlitePool, SqliteStoreError> {
        let absent = match self.create_missing {
            true => Absent::Make,
            false => Absent::Refuse,
        };
        self.open(tenant_id, absent).await
    }

    /// Makes a workspace's file, or opens it if it is already there, and
    /// returns its migrated pool, whether or not these databases are
    /// [`existing_only`](SqliteTenantDatabases::existing_only), and also
    /// after a [`wipe`](Self::wipe).
    pub async fn create(&self, tenant_id: Uuid) -> Result<SqlitePool, SqliteStoreError> {
        self.open(tenant_id, Absent::MakeAnew).await
    }

    fn wiped(&self) -> MutexGuard<'_, HashSet<Uuid>> {
        marked(&self.wiped)
    }

    /// Lets a wiped workspace be opened here again. A database a wipe had to
    /// leave open is closed first.
    async fn start_again(&self, pools: &mut Pools, tenant_id: Uuid) {
        if self.wiped().contains(&tenant_id) {
            close_one(pools, tenant_id, after(CLOSE_WAIT)).await;
            self.wiped().remove(&tenant_id);
        }
    }

    /// Says that a workspace is about to start again, for whoever makes its
    /// key before [`import_copy`](Self::import_copy): from now on, an
    /// opening that a wipe gave up on leaves the key alone.
    pub async fn starting(&self, tenant_id: Uuid) {
        self.starts(tenant_id).await;
    }

    /// Counts a start of the workspace, before its key is asked for, and
    /// answers its number.
    async fn starts(&self, tenant_id: Uuid) -> u64 {
        let starts = starts_of(&self.path_for(tenant_id));
        let mut starts = starts.lock().await;
        *starts += 1;
        *starts
    }

    /// Gives up the opening numbered `start`, whose workspace was wiped
    /// meanwhile. The keystore may have made a key for it after the wipe
    /// destroyed the old one, so it is destroyed too, unless the workspace
    /// has begun again since: the key is then that one's.
    async fn give_up(&self, tenant_id: Uuid, start: u64) -> SqliteStoreError {
        if let Some(keys) = &self.keys {
            let starts = starts_of(&self.path_for(tenant_id));
            let starts = starts.lock().await;
            if *starts == start && keys.destroy(tenant_id).await.is_err() {
                tracing::warn!("the key of a wiped workspace could not be destroyed again");
            }
        }
        SqliteStoreError::Missing
    }

    /// Makes a workspace's file, empty, which SQLite reads as an empty
    /// database, unless it is there already or the workspace is wiped. Only
    /// this makes one: the connections open files that exist. A connection
    /// is opened on a thread that goes on when whoever asked for it is gone,
    /// and that no close waits for, so one allowed to make the file could
    /// make it again after a wipe.
    fn make_file(&self, tenant_id: Uuid, path: &Path) -> Result<(), SqliteStoreError> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // What SQLite gives the files it makes.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o644);
        let wiped = self.wiped();
        if wiped.contains(&tenant_id) {
            return Err(SqliteStoreError::Missing);
        }
        match options.open(path) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
            Err(error) => Err(sqlx::Error::Io(error).into()),
        }
    }

    async fn open(&self, tenant_id: Uuid, absent: Absent) -> Result<SqlitePool, SqliteStoreError> {
        let suspended = || self.suspended.load(Ordering::SeqCst);
        // Before waiting: a lock holds the pools while it closes them.
        if suspended() {
            return Err(SqliteStoreError::Suspended);
        }
        let mut pools = self.pools.lock().await;
        if suspended() {
            return Err(SqliteStoreError::Suspended);
        }
        // Before the open databases: a wipe that ran out of time leaves this
        // one among them until it can close it.
        if absent == Absent::MakeAnew {
            self.start_again(&mut pools, tenant_id).await;
        } else if self.wiped().contains(&tenant_id) {
            return Err(SqliteStoreError::Missing);
        }
        if let Some(pool) = pools.get(&tenant_id) {
            return Ok(pool.clone());
        }
        let path = self.path_for(tenant_id);
        // Checked while holding the pools, which a wipe holds too.
        if absent == Absent::Refuse && !path.is_file() {
            return Err(SqliteStoreError::Missing);
        }
        std::fs::create_dir_all(&self.directory).map_err(sqlx::Error::Io)?;
        let mut options = SqliteConnectOptions::from_str("sqlite://")?
            .filename(&path)
            // Never by a connection ([`make_file`](Self::make_file)).
            .create_if_missing(false)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(5))
            // Negative: a size in KiB rather than in pages.
            .pragma("cache_size", format!("-{PAGE_CACHE_KIB}"));
        let start = self.starts(tenant_id).await;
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
                .pragma("key", sqlcipher_key(&key))
                .disable_statement_logging();
        }
        if absent != Absent::Refuse {
            match self.make_file(tenant_id, &path) {
                Err(SqliteStoreError::Missing) => return Err(self.give_up(tenant_id, start).await),
                made => made?,
            }
        } else if self.wiped().contains(&tenant_id) {
            return Err(self.give_up(tenant_id, start).await);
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
                close_fully(&pool, after(CLOSE_WAIT)).await;
                return match error {
                    sqlx::Error::Database(_) => Err(SqliteStoreError::Key),
                    other => Err(other.into()),
                };
            }
        }
        self.migrate(&pool).await?;
        // A wipe that ran out of time deleted the file meanwhile.
        if self.wiped().contains(&tenant_id) {
            close_fully(&pool, after(CLOSE_WAIT)).await;
            return Err(self.give_up(tenant_id, start).await);
        }
        pools.insert(tenant_id, pool.clone());
        // The device locked meanwhile. The lock closes this one too, once it
        // has the pools ([`suspend`](Self::suspend)).
        if suspended() {
            return Err(SqliteStoreError::Suspended);
        }
        Ok(pool)
    }

    /// A write transaction on a workspace's file.
    pub async fn begin(
        &self,
        tenant_id: Uuid,
    ) -> Result<Transaction<'static, Sqlite>, SqliteStoreError> {
        let pool = self.pool(tenant_id).await?;
        Ok(begin_write(&pool).await?)
    }

    /// A transaction that only reads a workspace's file: one snapshot,
    /// without the write lock, so writes go on meanwhile.
    pub async fn begin_read(
        &self,
        tenant_id: Uuid,
    ) -> Result<Transaction<'static, Sqlite>, SqliteStoreError> {
        let pool = self.pool(tenant_id).await?;
        Ok(begin_as(&pool, "BEGIN DEFERRED").await?)
    }

    async fn migrate(&self, pool: &SqlitePool) -> Result<(), SqliteStoreError> {
        let mut tx = begin_write(pool).await?;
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

/// How long closing files waits in all, for files and connections still in
/// use. A device that locks makes its files unreadable seconds later.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// How long a wipe waits in all. It must happen, so past this it goes on:
/// what a straggler then writes has no key left to open it, or fails, and
/// is swept or deleted later.
const WIPE_WAIT: Duration = Duration::from_secs(10);

/// When to stop waiting for the files' gates, and when for connections too:
/// a gate that never opens leaves time to close the connections.
fn deadlines(wait: Duration) -> (tokio::time::Instant, tokio::time::Instant) {
    let start = tokio::time::Instant::now();
    (start + wait - CLOSE_WAIT.min(wait / 2), start + wait)
}

fn marked(wiped: &std::sync::Mutex<HashSet<Uuid>>) -> MutexGuard<'_, HashSet<Uuid>> {
    // Each use is one insertion, removal or look, so a panic elsewhere leaves
    // the set sound.
    wiped.lock().unwrap_or_else(PoisonError::into_inner)
}

fn after(wait: Duration) -> tokio::time::Instant {
    tokio::time::Instant::now() + wait
}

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
/// `deadline` has passed with connections still in use.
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
/// The key pragma's value for `key`. Every keyed connection takes its key
/// from here, so OpenSSL is initialised without its exit handler before
/// SQLCipher first uses it, whichever way the connection was reached
/// (see [`SqliteTenantDatabases::new`]). This holds for the OpenSSL that
/// `libsqlite3-sys` vendors: a system OpenSSL older than 1.1.1b, or
/// LibreSSL, has no such option.
fn sqlcipher_key(key: &crate::keys::DatabaseKey) -> String {
    #[cfg(feature = "encryption")]
    openssl_sys::init();
    key.sqlcipher_literal()
}

/// Copies the connection's main database into a new file at `path`
/// encrypted with `key`, attached as `name`, then does `finish`
/// on the copy in the same transaction. ATTACH cannot run inside a transaction, so the
/// copy is attached first and detached last.
#[cfg(feature = "encryption")]
enum Finish<'a> {
    /// A new copy: its manifest goes in, and `cleared` tables are emptied.
    AddManifest {
        manifest: &'a str,
        cleared: &'a [&'a str],
        /// The table that keeps files' keys: a copy with any is refused.
        file_keys: Option<&'a str>,
    },
    /// A restored workspace: the copy's manifest is not part of it, and
    /// `cleared` tables are emptied.
    DropManifest { cleared: &'a [&'a str] },
}

#[cfg(feature = "encryption")]
async fn copy_into(
    connection: &mut sqlx::SqliteConnection,
    path: &std::path::Path,
    key: &DatabaseKey,
    name: &str,
    finish: Finish<'_>,
) -> Result<(), SqliteStoreError> {
    let path = path.to_str().ok_or(SqliteStoreError::NotUnicodePath)?;
    // Table names go into statements, so they are checked before anything
    // is attached or written.
    match &finish {
        Finish::AddManifest { cleared, .. } | Finish::DropManifest { cleared } => {
            plain_table_names(cleared)?;
        }
    }
    let clears = matches!(&finish, Finish::AddManifest { cleared, .. } if !cleared.is_empty());
    // The key is a literal in the statement, as SQLCipher requires; the
    // connection's statement logging is off, so it never reaches a log.
    sqlx::query(&format!(
        "ATTACH DATABASE ?1 AS {name} KEY {}",
        sqlcipher_key(key)
    ))
    .bind(path)
    .execute(&mut *connection)
    .await?;
    let copied = async {
        if clears {
            // Set on the new, empty copy before the export makes any table:
            // pages the emptied tables free are moved out and the file
            // truncated when the transaction commits, so the copy has no
            // free pages. Unlike a VACUUM this builds no transient copy,
            // which the bundled SQLCipher would keep in memory on Android
            // (built with SQLITE_TEMP_STORE=3, which no pragma changes).
            sqlx::query(&format!("PRAGMA {name}.auto_vacuum = FULL"))
                .execute(&mut *connection)
                .await?;
        }
        let mut tx = sqlx::Connection::begin(&mut *connection).await?;
        // SQLite ignores the setting without a word once the file's page
        // layout is fixed, so it is read back rather than trusted.
        if clears {
            let mode: i64 = sqlx::query_scalar(&format!("PRAGMA {name}.auto_vacuum"))
                .fetch_one(&mut *tx)
                .await?;
            if mode != 1 {
                return Err(SqliteStoreError::CopyNotCompact);
            }
        }
        // Reads the schema first, which starts the transaction's snapshot
        // and loads what other connections changed since this one last
        // looked (the migrations, for a file just made): the export does
        // not prepare its statements again when it finds the schema
        // changed, as ordinary statements do.
        sqlx::query("SELECT count(*) FROM main.sqlite_master")
            .execute(&mut *tx)
            .await?;
        sqlx::query(&format!("SELECT sqlcipher_export('{name}')"))
            .execute(&mut *tx)
            .await?;
        match finish {
            Finish::AddManifest {
                manifest,
                cleared,
                file_keys,
            } => {
                // Asked of the copy itself, so the answer is about what was
                // exported, whatever is erased from the workspace meanwhile.
                // Refused here, the keys are never committed to it.
                if let Some(table) = file_keys {
                    if holds_files(&mut tx, name, table).await? {
                        return Err(SqliteStoreError::FilesNotCopied);
                    }
                }
                if !cleared.is_empty() {
                    // Deleted content is overwritten, so the copy keeps no
                    // trace of the rows. The bundled SQLCipher already
                    // forces this for keyed databases; it is said here so
                    // the copy does not depend on that.
                    sqlx::query(&format!("PRAGMA {name}.secure_delete = ON"))
                        .execute(&mut *tx)
                        .await?;
                }
                empty_tables(&mut tx, name, cleared).await?;
                sqlx::query(&format!(
                    "CREATE TABLE {name}.backup_manifest (format INTEGER NOT NULL, manifest TEXT NOT NULL)"
                ))
                .execute(&mut *tx)
                .await?;
                sqlx::query(&format!(
                    "INSERT INTO {name}.backup_manifest (format, manifest) VALUES (1, ?1)"
                ))
                .bind(manifest)
                .execute(&mut *tx)
                .await?;
            }
            Finish::DropManifest { cleared } => {
                empty_tables(&mut tx, name, cleared).await?;
                sqlx::query(&format!("DROP TABLE {name}.backup_manifest"))
                    .execute(&mut *tx)
                    .await?;
            }
        }
        // The rows were never in the copy outside this transaction, which
        // wrote it and emptied them together.
        tx.commit().await?;
        if clears {
            let free: i64 = sqlx::query_scalar(&format!("PRAGMA {name}.freelist_count"))
                .fetch_one(&mut *connection)
                .await?;
            if free != 0 {
                return Err(SqliteStoreError::CopyNotCompact);
            }
        }
        Ok::<(), SqliteStoreError>(())
    }
    .await;
    let detached = sqlx::query(&format!("DETACH DATABASE {name}"))
        .execute(&mut *connection)
        .await;
    copied?;
    detached?;
    Ok(())
}

/// Whether any row of `table`, already checked, in the database `name` holds
/// a file's key. A database without the table holds none.
#[cfg(feature = "encryption")]
async fn holds_files(
    connection: &mut sqlx::SqliteConnection,
    name: &str,
    table: &str,
) -> Result<bool, SqliteStoreError> {
    let present: bool = sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 FROM {name}.sqlite_master WHERE type = 'table' AND name = ?1)"
    ))
    .bind(table)
    .fetch_one(&mut *connection)
    .await?;
    if !present {
        return Ok(false);
    }
    Ok(sqlx::query_scalar(&format!(
        "SELECT EXISTS (SELECT 1 FROM {name}.{table} WHERE sealing_key IS NOT NULL)"
    ))
    .fetch_one(&mut *connection)
    .await?)
}

/// Empties `tables`, already checked, in the attached database `name`; one
/// it does not have is passed over.
#[cfg(feature = "encryption")]
async fn empty_tables(
    connection: &mut sqlx::SqliteConnection,
    name: &str,
    tables: &[&str],
) -> Result<(), SqliteStoreError> {
    for table in tables {
        let present: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {name}.sqlite_master WHERE type = 'table' AND name = ?1"
        ))
        .bind(*table)
        .fetch_one(&mut *connection)
        .await?;
        if present > 0 {
            sqlx::query(&format!("DELETE FROM {name}.{table}"))
                .execute(&mut *connection)
                .await?;
        }
    }
    Ok(())
}

/// The manifest of a copy to restore, once its key opens it and every
/// migration it holds is one of `migrations`.
#[cfg(feature = "encryption")]
async fn read_copy(
    copy: &mut sqlx::SqliteConnection,
    migrations: &[TenantMigration],
) -> Result<String, SqliteStoreError> {
    use sqlx::Row;
    let manifest: String = sqlx::query("SELECT manifest FROM backup_manifest WHERE format = 1")
        .fetch_one(&mut *copy)
        .await
        .map_err(|_| SqliteStoreError::NotACopy)?
        .try_get(0)
        .map_err(|_| SqliteStoreError::NotACopy)?;
    let applied = sqlx::query("SELECT owner, id FROM migration_ledger")
        .fetch_all(&mut *copy)
        .await
        .map_err(|_| SqliteStoreError::NotACopy)?;
    for row in applied {
        let owner: String = row.try_get(0).map_err(|_| SqliteStoreError::NotACopy)?;
        let id: String = row.try_get(1).map_err(|_| SqliteStoreError::NotACopy)?;
        if !migrations
            .iter()
            .any(|known| known.owner == owner && known.id == id)
        {
            return Err(SqliteStoreError::NewerCopy);
        }
    }
    Ok(manifest)
}

/// Refuses a table name that is not plain lowercase letters and
/// underscores, since names go into statements.
#[cfg(feature = "encryption")]
fn plain_table_names(tables: &[&str]) -> Result<(), SqliteStoreError> {
    match tables.iter().find(|table| {
        table.is_empty()
            || !table
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    }) {
        Some(table) => Err(SqliteStoreError::NotATableName((*table).to_owned())),
        None => Ok(()),
    }
}

/// Flushes a closed file's contents to disk. The file is opened for
/// writing, never read-only: on Windows `sync_all` (`FlushFileBuffers`)
/// needs write access and fails on a read-only handle, while Unix accepts
/// either.
pub fn sync_file(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)?
        .sync_all()
}

/// Flushes the directory that holds `path`, so a rename into it survives
/// a power cut. Best effort: a failure is logged, without the path, and
/// ignored. A bare file name's directory is the current one.
#[cfg(all(feature = "encryption", not(windows)))]
fn sync_directory_of(path: &std::path::Path) {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => std::path::Path::new("."),
    };
    if std::fs::File::open(directory)
        .and_then(|directory| directory.sync_all())
        .is_err()
    {
        tracing::warn!("the directory of a backup copy could not be flushed");
    }
}

/// Whether there is no database at `path`: no file, or an empty one, with
/// nothing in its logs. One that cannot be looked at may hold something.
fn holds_nothing(path: &Path) -> bool {
    ["", "-wal", "-journal"].iter().all(|suffix| {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match std::fs::symlink_metadata(&file) {
            Ok(found) => found.is_file() && found.len() == 0,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    })
}

/// Removes a file a failed copy left, with any journal SQLite made for it.
#[cfg(feature = "encryption")]
fn remove_with_logs(path: &std::path::Path) {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let _ = std::fs::remove_file(&file);
    }
}

/// Begins a write transaction, which holds the file's write lock.
async fn begin_write(pool: &SqlitePool) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
    begin_as(pool, "BEGIN IMMEDIATE").await
}

/// Begins a transaction with `statement`.
///
/// The `BEGIN` runs in a task of its own, so it always comes to its end:
/// sqlx waits once more after a `BEGIN` it was given has run, and a caller
/// dropped just then would hand the connection back with the transaction
/// open. That connection would keep the lock, and later writes would fail.
/// When the caller has gone, the finished transaction is dropped in the
/// task, which rolls it back.
///
/// The connection is had before that, in the caller: one that goes away
/// while it waits leaves the queue, and nothing it left behind can open the
/// file again after a wipe.
async fn begin_as(
    pool: &SqlitePool,
    statement: &'static str,
) -> Result<Transaction<'static, Sqlite>, sqlx::Error> {
    let connection = pool.acquire().await?;
    let begin = Transaction::begin(connection, Some(statement.into()));
    match tokio::spawn(begin.in_current_span()).await {
        Ok(begun) => begun,
        Err(ended) => match ended.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            // The runtime is shutting down.
            Err(_) => Err(sqlx::Error::WorkerCrashed),
        },
    }
}

async fn close_fully(pool: &SqlitePool, deadline: tokio::time::Instant) {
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

async fn close_one(pools: &mut Pools, tenant_id: Uuid, deadline: tokio::time::Instant) {
    if let Some(pool) = pools.remove(&tenant_id) {
        close_fully(&pool, deadline).await;
    }
}

/// Closes every pool at once, so one held for long takes no time from the
/// others.
async fn close_each(pools: &mut Pools, deadline: tokio::time::Instant) {
    let mut closing = tokio::task::JoinSet::new();
    for (_, pool) in pools.drain() {
        closing.spawn(async move { close_fully(&pool, deadline).await });
    }
    while closing.join_next().await.is_some() {}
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

    /// The handle `sync_file` flushes is a writable one, which Windows
    /// needs; the read-only case fails only there and is not reproduced
    /// on this platform. This checks it flushes a closed file and keeps
    /// its contents.
    #[test]
    fn sync_file_flushes_a_closed_file_and_keeps_it() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("copy");
        std::fs::write(&path, b"complete copy").expect("write");
        sync_file(&path).expect("synced");
        assert_eq!(std::fs::read(&path).expect("read"), b"complete copy");
        assert!(sync_file(&directory.path().join("missing")).is_err());
    }

    const WIDGETS: TenantMigration = TenantMigration {
        owner: "example.widgets",
        id: "0001_widgets",
        sql: "CREATE TABLE p_widgets (tenant_id TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (tenant_id, id));",
    };

    /// Copies a workspace while `meanwhile` runs, just after the copy read
    /// it, and answers what came of it and the names left where it went.
    #[cfg(feature = "encryption")]
    async fn copied_while(
        before: &str,
        meanwhile: &str,
    ) -> (Result<(), SqliteStoreError>, Vec<String>) {
        const FILES: TenantMigration = TenantMigration {
            owner: "test.files",
            id: "0001_files",
            sql: "CREATE TABLE held_files (tenant_id TEXT NOT NULL, sealing_key BLOB)",
        };
        let directory = tempfile::tempdir().expect("dir");
        let databases = SqliteTenantDatabases::new(directory.path().join("live"), &[FILES])
            .with_keys(Arc::new(crate::keys::MemoryKeys::new()))
            .with_file_keys_in("held_files");
        let tenant = Uuid::now_v7();
        let pool = databases.create(tenant).await.expect("workspace");
        sqlx::query(before).execute(&pool).await.expect("before");
        let copies = directory.path().join("copies");
        std::fs::create_dir(&copies).expect("copies");
        let key = DatabaseKey::generate();
        let change = async {
            sqlx::query(meanwhile).execute(&pool).await.expect("change");
        };
        let copied = databases
            .export_copy_and(tenant, &copies.join("copy"), &key, "{}", change)
            .await;
        databases.close_all().await;
        let left = std::fs::read_dir(&copies)
            .expect("copies")
            .map(|entry| {
                let name = entry.expect("entry").file_name();
                name.into_string().expect("name")
            })
            .collect();
        (copied, left)
    }

    #[cfg(feature = "encryption")]
    const SAVE: &str = "INSERT INTO held_files (tenant_id, sealing_key) VALUES ('t', x'07')";

    #[cfg(feature = "encryption")]
    #[tokio::test]
    async fn a_file_saved_while_a_copy_is_made_refuses_the_copy() {
        let (copied, left) = copied_while("SELECT 1", SAVE).await;
        assert!(matches!(copied, Err(SqliteStoreError::FilesNotCopied)));
        assert!(left.is_empty(), "{left:?}");
    }

    /// The copy still has the file's key and its record, and the file itself
    /// is gone: restored, it would hold a file nobody can read.
    #[cfg(feature = "encryption")]
    #[tokio::test]
    async fn a_file_erased_while_a_copy_is_made_refuses_the_copy() {
        for erase in [
            "UPDATE held_files SET sealing_key = NULL",
            "DELETE FROM held_files",
        ] {
            let (copied, left) = copied_while(SAVE, erase).await;
            assert!(
                matches!(copied, Err(SqliteStoreError::FilesNotCopied)),
                "{copied:?}"
            );
            assert!(left.is_empty(), "{left:?}");
        }
        // One erased before is no part of the copy.
        let marker = "INSERT INTO held_files (tenant_id) VALUES ('t')";
        let (copied, left) = copied_while(marker, "SELECT 1").await;
        copied.expect("copied");
        assert_eq!(left, ["copy"]);
    }

    /// A read goes on beside a write, sees none of it, and holds up none.
    #[tokio::test]
    async fn a_read_transaction_waits_for_no_writer_and_keeps_none_waiting() {
        let directory = tempfile::tempdir().expect("temp dir");
        let files = SqliteTenantDatabases::new(directory.path(), &[WIDGETS]);
        let tenant = Uuid::now_v7();
        let add = "INSERT INTO p_widgets (tenant_id, id) VALUES ('t', ?1)";
        let mut write = files.begin(tenant).await.expect("write");
        sqlx::query(add)
            .bind("a")
            .execute(&mut *write)
            .await
            .expect("add");
        let mut read = files.begin_read(tenant).await.expect("read");
        let count = "SELECT count(*) FROM p_widgets";
        let seen: i64 = sqlx::query_scalar(count)
            .fetch_one(&mut *read)
            .await
            .expect("count");
        assert_eq!(seen, 0);
        write.commit().await.expect("commit");
        let mut write = files.begin(tenant).await.expect("a write while reading");
        sqlx::query(add)
            .bind("b")
            .execute(&mut *write)
            .await
            .expect("add");
        write.commit().await.expect("commit");
    }

    /// Polls `future` at most `polls` times, then drops it: a request whose
    /// caller went away while it waited.
    async fn dropped_after<F: std::future::Future>(polls: usize, future: F) -> Option<F::Output> {
        let mut future = Box::pin(future);
        let mut left = polls;
        std::future::poll_fn(move |context| {
            if left == 0 {
                return std::task::Poll::Ready(None);
            }
            left -= 1;
            future.as_mut().poll(context).map(Some)
        })
        .await
    }

    /// A write that is dropped while it begins leaves no transaction open:
    /// one left open would keep the file's write lock, and every later
    /// write would fail until the app restarts.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_dropped_while_it_begins_leaves_the_file_unlocked() {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = SqliteTenantDatabases::new(directory.path(), &[WIDGETS]);
        let tenant = Uuid::now_v7();
        databases.pool(tenant).await.expect("open");
        for round in 0..400 {
            let polls = 1 + round % 6;
            drop(dropped_after(polls, databases.begin(tenant)).await);
            let tx = databases
                .begin(tenant)
                .await
                .unwrap_or_else(|error| panic!("round {round}, {polls} polls: {error}"));
            tx.rollback().await.expect("rollback");
        }
    }

    /// The same for one dropped while it still waits for another write.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_write_dropped_while_it_waits_for_another_leaves_the_file_unlocked() {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = SqliteTenantDatabases::new(directory.path(), &[WIDGETS]);
        let tenant = Uuid::now_v7();
        for wait in [0, 1, 5, 20] {
            let other = databases.begin(tenant).await.expect("another write");
            let waiting = tokio::time::timeout(
                Duration::from_millis(wait),
                dropped_after(usize::MAX, databases.begin(tenant)),
            )
            .await;
            assert!(waiting.is_err(), "it waits for the other write");
            other.rollback().await.expect("rollback");
            let tx = databases.begin(tenant).await.expect("a later write");
            tx.rollback().await.expect("rollback");
        }
    }

    /// What a dropped write leaves running opens no file: a workspace wiped
    /// after it stays gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_workspace_wiped_after_a_dropped_write_stays_gone() {
        for polls in 1..24 {
            let directory = tempfile::tempdir().expect("temp dir");
            let databases = SqliteTenantDatabases::new(directory.path(), &[WIDGETS]);
            let tenant = Uuid::now_v7();
            drop(dropped_after(polls, databases.begin(tenant)).await);
            databases.wipe(tenant).await.expect("wiped");
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert!(!databases.path_for(tenant).exists(), "{polls} polls");
        }
    }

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

    /// What happens when a step numbered below one a file already applied
    /// appears later (two changes merged in the other order): the file
    /// applies it on its next open, after the higher one, while a new file
    /// applies the two in list order. The runner does not refuse this: a
    /// refusal would leave a workspace file that cannot be opened at all,
    /// and lists exist whose numbers were never contiguous. Keeping a new
    /// step numbered above every merged one is checked before merge
    /// (`scripts/check-migration-numbers.sh`).
    #[tokio::test]
    async fn a_lower_numbered_step_added_later_is_applied_after_the_higher_one() {
        const FIRST: TenantMigration = TenantMigration {
            owner: "example.widgets",
            id: "0001_first",
            sql: "CREATE TABLE p_first (tenant_id TEXT NOT NULL);",
        };
        const LATE: TenantMigration = TenantMigration {
            owner: "example.widgets",
            id: "0002_late",
            sql: "CREATE TABLE p_late (tenant_id TEXT NOT NULL);",
        };
        const THIRD: TenantMigration = TenantMigration {
            owner: "example.widgets",
            id: "0003_third",
            sql: "CREATE TABLE p_third (tenant_id TEXT NOT NULL);",
        };
        async fn applied(databases: &SqliteTenantDatabases, tenant: Uuid) -> Vec<String> {
            let pool = databases.pool(tenant).await.expect("pool");
            sqlx::query_scalar(
                "SELECT id FROM migration_ledger WHERE owner = 'example.widgets' ORDER BY rowid",
            )
            .fetch_all(&pool)
            .await
            .expect("ledger")
        }
        let directory = tempfile::tempdir().expect("temp dir");
        let old_file = Uuid::now_v7();
        let before = SqliteTenantDatabases::new(directory.path(), &[FIRST, THIRD]);
        assert_eq!(
            applied(&before, old_file).await,
            ["0001_first", "0003_third"]
        );
        before.close_all().await;

        let after = SqliteTenantDatabases::new(directory.path(), &[FIRST, LATE, THIRD]);
        assert_eq!(
            applied(&after, old_file).await,
            ["0001_first", "0003_third", "0002_late"],
            "the file that had the higher step applies the lower one after it"
        );
        assert_eq!(
            applied(&after, Uuid::now_v7()).await,
            ["0001_first", "0002_late", "0003_third"],
            "a new file applies them in list order"
        );
        after.close_all().await;
    }
}
