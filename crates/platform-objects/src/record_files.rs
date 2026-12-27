//! The files that records hold (ADR 0055 §§2-5): saving one with its record,
//! reading it, erasing it, and sweeping up what a crash left.
//!
//! The bytes are sealed files behind the file port
//! ([`platform_storage::files`]). The `record_files` table ties each to one
//! record and one field and holds its key, so a file without a row that
//! holds a key can be opened by nobody.
//!
//! **Saving** ([`RecordFiles::save`]) seals the file first, durably, then
//! adds the row and whatever the caller attaches it to in one transaction.
//! A refusal known to be final deletes the file. After anything else, such as
//! the device locking or the caller giving up, the [`PendingFile`] still
//! holds what it takes to save it again, since it may be the only copy.
//!
//! **Erasing** is the transaction's ([`ObjectTx::erase_files`] and the
//! purge): the key goes with the commit and the file after it.
//!
//! **The sweep** ([`RecordFiles::sweep`]) deletes the files no key opens.
//!
//! Nothing here checks who may read or change a record: the engine does,
//! before it calls ([`crate::file_fields`]).

use crate::service::ARCHIVE_DELETED;
use crate::{ObjectError, ObjectStore, ObjectTx};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_storage::files::{
    new_file_id, open, seal, EnteredFiles, FileKey, FileName, FileNote, FileStore,
};
pub use platform_storage::files::{FileError, FileVariant};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

/// The conflict a store without files answers.
pub const FILES_UNAVAILABLE: &str = "files.unavailable";

/// How many files the sweep looks at each time it passes the gate, so a
/// device that locks never waits for all of them.
const SWEEP_BATCH: usize = 100;

/// One file's row. Its `Debug` shows no key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordFile {
    pub id: Uuid,
    pub record_id: Uuid,
    pub field_id: Uuid,
    /// `None` once the file is erased: the row is then only a marker that
    /// its copies in backups may still have to go.
    pub key: Option<FileKey>,
    /// The content's hash in lowercase hex, which goes with the key.
    pub sha256: Option<String>,
    pub bytes: u64,
    /// The preview's size, if there is one.
    pub preview_bytes: Option<u64>,
    pub added_at: DateTime<Utc>,
    /// When the record stopped holding it.
    pub removed_at: Option<DateTime<Utc>>,
}

/// The most refusals a workspace keeps for its members, the last ones.
pub const REFUSED_FILES_MAX: usize = 100;
/// No code is longer.
const REFUSAL_CODE_MAX: usize = 100;

/// An image that could not be saved: which it was, and why. Its bytes are
/// gone, and nothing here says anything of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedImage {
    pub id: Uuid,
    pub record_id: Uuid,
    pub field_id: Uuid,
    /// When it was taken, or signed.
    pub at: DateTime<Utc>,
    /// The refusal's stable code.
    pub code: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RecordFileError {
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Objects(#[from] ObjectError),
}

/// What saving a file also changes, in the same transaction: the record's
/// reference to it, through the record's ordinary save.
#[async_trait]
pub trait AttachFile: Send {
    async fn attach(&mut self, tx: &mut dyn ObjectTx, file: &RecordFile)
        -> Result<(), ObjectError>;
}

/// A file on its way to its record. Its owner keeps it until
/// [`RecordFiles::save`] answers that it is saved or refused: while it
/// exists the sweep leaves its file alone, and dropping it gives the file
/// up. A save given up half way changes nothing of that. Its `Debug` shows
/// neither the key nor the content.
pub struct PendingFile {
    file: RecordFile,
    key: FileKey,
    stage: Stage,
    _note: FileNote,
}

/// Where a pending file is.
enum Stage {
    /// Only in memory; what is on disk of it, if anything, is not whole.
    Unsealed {
        original: Vec<u8>,
        preview: Option<Vec<u8>>,
    },
    /// Sealed and safe on disk.
    Sealed,
    /// Refused for good, and deleted. Another try gets the same answer.
    Refused(ObjectError),
}

impl PendingFile {
    pub fn id(&self) -> Uuid {
        self.file.id
    }

    /// Says it was added at the engine's own time.
    pub(crate) fn added_at(mut self, at: DateTime<Utc>) -> Self {
        self.file.added_at = at;
        self
    }

    fn refusal(&self) -> Option<ObjectError> {
        match &self.stage {
            Stage::Refused(error) => refusal(error),
            Stage::Unsealed { .. } | Stage::Sealed => None,
        }
    }
}

impl std::fmt::Debug for PendingFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingFile")
            .field("id", &self.file.id)
            .field("sealed", &matches!(self.stage, Stage::Sealed))
            .finish_non_exhaustive()
    }
}

/// Why a file was not saved.
#[derive(Debug)]
pub enum Unsaved {
    /// A rule or a permission refused it. The file is deleted.
    Refused(ObjectError),
    /// The device locked, storage failed, or something else that another
    /// try may pass: the file is kept, to be saved again.
    Kept(RecordFileError),
}

/// Whether the sweep leaves the markers of erased files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markers {
    /// A backup may hold their copies.
    Keep,
    /// The workspace never made a backup, so there is no copy to remove.
    Forget,
}

/// What a sweep did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    /// Files deleted because no key opens them.
    pub deleted: u64,
    /// Files erased because their record is gone.
    pub erased: u64,
    /// Files that should have gone and could not be deleted.
    pub failed: u64,
    /// Markers forgotten.
    pub forgotten: u64,
}

/// One workspace's files.
#[derive(Clone)]
pub struct RecordFiles {
    store: Arc<dyn ObjectStore>,
    files: Arc<dyn FileStore>,
    workspace: Uuid,
}

impl RecordFiles {
    /// `files` must be the ones kept beside `store`'s workspaces.
    pub fn new(store: Arc<dyn ObjectStore>, files: Arc<dyn FileStore>, workspace: Uuid) -> Self {
        Self {
            store,
            files,
            workspace,
        }
    }

    fn name(&self, id: Uuid, variant: FileVariant) -> FileName {
        FileName {
            workspace: self.workspace,
            id,
            variant,
        }
    }

    /// A new file for a record's field, under a new id and key. Nothing is
    /// written yet.
    pub fn prepare(
        &self,
        record_id: Uuid,
        field_id: Uuid,
        original: Vec<u8>,
        preview: Option<Vec<u8>>,
    ) -> Result<PendingFile, FileError> {
        self.prepare_as(new_file_id()?, record_id, field_id, original, preview)
    }

    /// [`Self::prepare`], under an id [`new_file_id`] gave.
    pub(crate) fn prepare_as(
        &self,
        id: Uuid,
        record_id: Uuid,
        field_id: Uuid,
        original: Vec<u8>,
        preview: Option<Vec<u8>>,
    ) -> Result<PendingFile, FileError> {
        let too_large = |content: &[u8], variant: FileVariant| content.len() > variant.max_bytes();
        if too_large(&original, FileVariant::Original)
            || preview
                .as_ref()
                .is_some_and(|preview| too_large(preview, FileVariant::Preview))
        {
            return Err(FileError::TooLarge);
        }
        let key = FileKey::generate()?;
        Ok(PendingFile {
            file: RecordFile {
                id,
                record_id,
                field_id,
                key: Some(key.clone()),
                sha256: Some(hash(&original)),
                bytes: original.len() as u64,
                preview_bytes: preview.as_ref().map(|preview| preview.len() as u64),
                added_at: Utc::now(),
                removed_at: None,
            },
            key,
            stage: Stage::Unsealed { original, preview },
            _note: self.files.in_use().note(id),
        })
    }

    /// Saves a file with its record: the first time, and again after
    /// [`Unsaved::Kept`] or a save that was given up. A save that was made
    /// although its answer was an error, or never came, is found by the
    /// file's id, and nothing is added twice.
    pub async fn save(
        &self,
        pending: &mut PendingFile,
        attach: &mut dyn AttachFile,
    ) -> Result<RecordFile, Unsaved> {
        let kept = |error: RecordFileError| Unsaved::Kept(error);
        // Never a row for a file that is gone.
        if let Some(again) = pending.refusal() {
            return Err(Unsaved::Refused(again));
        }
        // Once for the whole save, and before the database (ADR 0055 §3).
        let entered = self
            .files
            .enter(self.workspace)
            .await
            .map_err(|error| kept(error.into()))?;
        self.write(entered.as_ref(), pending)
            .await
            .map_err(|error| kept(error.into()))?;
        match self.save_row(&pending.file, attach).await {
            Ok(file) => Ok(file),
            Err((error, committing)) => {
                // Final only before anything was committed.
                let refused = match committing {
                    true => None,
                    false => refusal(&error),
                };
                let Some(refused) = refused else {
                    return Err(kept(error.into()));
                };
                pending.stage = Stage::Refused(refused);
                if let Err(error) = entered.remove(pending.file.id).await {
                    tracing::warn!(code = error.code(), "a refused file is left for the sweep");
                }
                Err(Unsaved::Refused(error))
            }
        }
    }

    /// Seals what is not on disk yet.
    async fn write(
        &self,
        entered: &dyn EnteredFiles,
        pending: &mut PendingFile,
    ) -> Result<(), FileError> {
        let (original, preview) = match &pending.stage {
            Stage::Unsealed { original, preview } => (original, preview),
            Stage::Sealed => return Ok(()),
            // Answered before anything is written.
            Stage::Refused(_) => return Err(FileError::Missing),
        };
        let id = pending.file.id;
        // What an earlier try left, if it ended half way.
        entered.remove(id).await?;
        let parts = [
            (FileVariant::Original, Some(original)),
            (FileVariant::Preview, preview.as_ref()),
        ];
        for (variant, content) in parts {
            if let Some(content) = content {
                let sealed = seal(&pending.key, self.name(id, variant), content)?;
                entered.put(id, variant, &sealed).await?;
            }
        }
        pending.stage = Stage::Sealed;
        Ok(())
    }

    /// The one transaction. An error says whether the commit was tried, and
    /// so may have been made.
    async fn save_row(
        &self,
        file: &RecordFile,
        attach: &mut dyn AttachFile,
    ) -> Result<RecordFile, (ObjectError, bool)> {
        let before = |error| (error, false);
        let mut tx = self.store.begin(self.workspace).await.map_err(before)?;
        if let Some(saved) = tx.record_file(file.id).await.map_err(before)? {
            return Ok(saved);
        }
        tx.add_record_file(file).await.map_err(before)?;
        attach.attach(tx.as_mut(), file).await.map_err(before)?;
        tx.commit().await.map_err(|error| (error, true))?;
        Ok(file.clone())
    }

    /// Keeps that an image was refused, for the members to be told of
    /// ([`crate::ObjectService::refused_files`]). Only the last
    /// [`REFUSED_FILES_MAX`] stay, and one whose record is purged is not
    /// kept. Keeping it again changes nothing.
    pub async fn keep_refusal(&self, refused: &RefusedImage) -> Result<(), ObjectError> {
        let refused = RefusedImage {
            code: refused.code.chars().take(REFUSAL_CODE_MAX).collect(),
            ..refused.clone()
        };
        let mut tx = self.store.begin(self.workspace).await?;
        tx.add_refused_file(&refused, REFUSED_FILES_MAX).await?;
        tx.commit().await
    }

    /// One variant of a file. The caller has checked that the member may
    /// read the record and the field, and that the record holds the file.
    pub async fn read(&self, id: Uuid, variant: FileVariant) -> Result<Vec<u8>, RecordFileError> {
        let entered = self.files.enter(self.workspace).await?;
        let mut tx = self.store.begin(self.workspace).await?;
        let file = tx.record_file(id).await?;
        tx.commit().await?;
        let file = file.ok_or(FileError::Missing)?;
        let key = file.key.ok_or(FileError::Missing)?;
        let bytes = match variant {
            FileVariant::Original => file.bytes,
            FileVariant::Preview => file.preview_bytes.ok_or(FileError::Missing)?,
        };
        let sealed = entered.get(id, variant).await?;
        drop(entered);
        let content = open(&key, self.name(id, variant), sealed)?;
        let as_saved = content.len() as u64 == bytes
            && (variant == FileVariant::Preview
                || file.sha256.as_deref() == Some(hash(&content).as_str()));
        if !as_saved {
            return Err(FileError::Damaged.into());
        }
        Ok(content)
    }

    /// Deletes the files no key opens, and erases those whose record is
    /// gone (ADR 0055 §4). Run at each opening, at each
    /// unlock and once a day. A failure
    /// deletes nothing more and is tried again next time.
    pub async fn sweep(&self, markers: Markers) -> Result<Swept, RecordFileError> {
        self.sweep_watched(markers, &Unwatched).await
    }

    async fn sweep_watched(
        &self,
        markers: Markers,
        watch: &dyn WatchSweep,
    ) -> Result<Swept, RecordFileError> {
        let mut swept = Swept::default();
        let mut tx = self.store.begin(self.workspace).await?;
        swept.erased = tx.erase_files_without_record().await?;
        tx.commit().await?;

        // In this order, so that a file saved meanwhile is never taken for
        // one left behind: whatever is listed was noted before it existed,
        // and its note goes only after its row is there to be read.
        let listed = self.files.enter(self.workspace).await?.list().await?;
        watch.after(SweepStep::Listed).await;
        for ids in listed.chunks(SWEEP_BATCH) {
            let entered = self.files.enter(self.workspace).await?;
            let unnoted: Vec<Uuid> = ids
                .iter()
                .copied()
                .filter(|id| !self.files.in_use().contains(*id))
                .collect();
            watch.after(SweepStep::Noted).await;
            let mut tx = self.store.begin(self.workspace).await?;
            let keyed = tx.keyed_files(&unnoted).await?;
            tx.commit().await?;
            watch.after(SweepStep::RowsRead).await;
            for id in unnoted.into_iter().filter(|id| !keyed.contains(id)) {
                match entered.remove(id).await {
                    Ok(()) => swept.deleted += 1,
                    Err(error) => {
                        tracing::warn!(code = error.code(), "a file could not be swept");
                        swept.failed += 1;
                    }
                }
            }
        }

        if markers == Markers::Forget {
            let mut tx = self.store.begin(self.workspace).await?;
            swept.forgotten = tx.forget_erased_files().await?;
            tx.commit().await?;
        }
        if swept != Swept::default() {
            tracing::info!(
                deleted = swept.deleted,
                erased = swept.erased,
                failed = swept.failed,
                forgotten = swept.forgotten,
                "files swept"
            );
        }
        Ok(swept)
    }
}

/// The sweep's steps, for the tests that save files between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SweepStep {
    Listed,
    Noted,
    RowsRead,
}

#[async_trait]
trait WatchSweep: Send + Sync {
    async fn after(&self, _step: SweepStep) {}
}

struct Unwatched;

impl WatchSweep for Unwatched {}

/// The conflicts a save of a record answers that another try of the same save
/// would meet again: a unique value another record holds, and a record or
/// its master in the recycle bin. And a signature that would replace another
/// than the member was asked about, which must not be tried until it can.
const FINAL_CONFLICTS: [&str; 4] = [
    "records.duplicate_value",
    ARCHIVE_DELETED,
    "records.master_deleted",
    crate::file_fields::SIGNATURE_CHANGED,
];

/// The refusal, to give again on another try, if a save was refused for good
/// rather than failed. Only what is known to be final is: the file may be the
/// only copy, so a code not listed keeps it. Nor is a version conflict, which
/// can pass on another try.
fn refusal(error: &ObjectError) -> Option<ObjectError> {
    match error {
        ObjectError::NotFound => Some(ObjectError::NotFound),
        ObjectError::PermissionDenied => Some(ObjectError::PermissionDenied),
        ObjectError::Validation(issues) => Some(ObjectError::Validation(issues.clone())),
        ObjectError::Refused(code, issues) => Some(ObjectError::Refused(code, issues.clone())),
        ObjectError::Conflict(code) if FINAL_CONFLICTS.contains(code) => {
            Some(ObjectError::Conflict(code))
        }
        ObjectError::Conflict(_)
        | ObjectError::VersionConflict
        | ObjectError::Database(_)
        | ObjectError::Invariant => None,
    }
}

fn hash(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
    use platform_storage::sqlite::SqliteTenantDatabases;
    use std::sync::Mutex;

    struct Device {
        _directory: tempfile::TempDir,
        databases: Arc<SqliteTenantDatabases>,
        files: RecordFiles,
        workspace: Uuid,
        record: Uuid,
    }

    impl Device {
        async fn new() -> Self {
            let directory = tempfile::tempdir().expect("dir");
            let workspace = Uuid::now_v7();
            let (databases, files) = launch(directory.path(), workspace);
            let record = Uuid::now_v7();
            let pool = databases.pool(workspace).await.expect("pool");
            sqlx::query(
                "INSERT INTO records (tenant_id, id, object_id, public_id, name, name_key, \
                   version, created_at, updated_at, touched_at) \
                 VALUES (?1, ?2, 'object', 'public', 'A', 'a', 1, '', '', '')",
            )
            .bind(workspace.to_string())
            .bind(record.to_string())
            .execute(&pool)
            .await
            .expect("record");
            Self {
                _directory: directory,
                databases,
                files,
                workspace,
                record,
            }
        }

        /// The app ended and starts again: nothing it held in memory is left.
        async fn relaunch(&mut self) {
            self.databases.close_all().await;
            (self.databases, self.files) = launch(self._directory.path(), self.workspace);
        }

        fn prepare(&self) -> PendingFile {
            self.files
                .prepare(
                    self.record,
                    Uuid::now_v7(),
                    b"original".to_vec(),
                    Some(b"preview".to_vec()),
                )
                .expect("prepared")
        }

        async fn saved(&self) -> Uuid {
            let mut pending = self.prepare();
            self.files
                .save(&mut pending, &mut Attached::default())
                .await
                .expect("saved")
                .id
        }

        async fn assert_reads(&self, id: Uuid) {
            for (variant, content) in [
                (FileVariant::Original, &b"original"[..]),
                (FileVariant::Preview, b"preview"),
            ] {
                assert_eq!(self.files.read(id, variant).await.expect("read"), content);
            }
        }

        fn on_disk(&self) -> Vec<String> {
            let mut names: Vec<String> =
                std::fs::read_dir(self.databases.files().folder_for(self.workspace))
                    .map(|entries| {
                        entries
                            .map(|entry| {
                                entry
                                    .expect("entry")
                                    .file_name()
                                    .into_string()
                                    .expect("name")
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            names.sort();
            names
        }

        async fn rows(&self) -> i64 {
            let pool = self.databases.pool(self.workspace).await.expect("pool");
            sqlx::query_scalar("SELECT count(*) FROM record_files")
                .fetch_one(&pool)
                .await
                .expect("rows")
        }

        /// Takes a file's key in a commit of its own, as an erasure does
        /// just before the app ends.
        async fn take_key(&self, id: Uuid) {
            let pool = self.databases.pool(self.workspace).await.expect("pool");
            sqlx::query("UPDATE record_files SET sealing_key = NULL, sha256 = NULL WHERE id = ?1")
                .bind(id.to_string())
                .execute(&pool)
                .await
                .expect("key taken");
        }
    }

    fn launch(
        directory: &std::path::Path,
        workspace: Uuid,
    ) -> (Arc<SqliteTenantDatabases>, RecordFiles) {
        let databases = Arc::new(SqliteTenantDatabases::new(directory, SQLITE_MIGRATIONS));
        let files = RecordFiles::new(
            Arc::new(SqliteObjectStore::new(databases.clone())),
            Arc::new(databases.files().clone()),
            workspace,
        );
        (databases, files)
    }

    /// Attaches with the answers given, in order, and then without fault.
    #[derive(Default)]
    struct Attached {
        answers: Vec<ObjectError>,
        times: usize,
    }

    #[async_trait]
    impl AttachFile for Attached {
        async fn attach(
            &mut self,
            tx: &mut dyn ObjectTx,
            file: &RecordFile,
        ) -> Result<(), ObjectError> {
            self.times += 1;
            // Its row is there to attach.
            assert!(tx.record_file(file.id).await?.is_some());
            match self.answers.is_empty() {
                true => Ok(()),
                false => Err(self.answers.remove(0)),
            }
        }
    }

    fn kept(unsaved: Result<RecordFile, Unsaved>) -> RecordFileError {
        match unsaved {
            Err(Unsaved::Kept(error)) => error,
            other => panic!("not kept: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_file_is_saved_with_its_record_and_read_back() {
        let device = Device::new().await;
        let id = device.saved().await;
        device.assert_reads(id).await;
        assert_eq!(device.on_disk(), [id.to_string(), format!("{id}.preview")]);
        let mut tx = device
            .files
            .store
            .begin(device.workspace)
            .await
            .expect("tx");
        let row = tx.record_file(id).await.expect("row").expect("a row");
        assert_eq!((row.bytes, row.preview_bytes), (8, Some(7)));
        assert_eq!(row.record_id, device.record);
        assert_eq!(row.sha256, Some(hash(b"original")));
        // No key in anything printed.
        let shown = format!("{row:?} {:?}", device.prepare());
        assert!(shown.contains("FileKey(..)"), "{shown}");
        let key = row.key.expect("key");
        for form in [
            format!("{:?}", key.as_bytes()),
            key.as_bytes().iter().map(|b| format!("{b:02x}")).collect(),
        ] {
            assert!(!shown.contains(&form));
        }
    }

    #[tokio::test]
    async fn a_file_without_a_preview_has_none() {
        let device = Device::new().await;
        let mut pending = device
            .files
            .prepare(device.record, Uuid::now_v7(), b"original".to_vec(), None)
            .expect("prepared");
        let id = device
            .files
            .save(&mut pending, &mut Attached::default())
            .await
            .expect("saved")
            .id;
        assert_eq!(device.on_disk(), [id.to_string()]);
        assert!(matches!(
            device.files.read(id, FileVariant::Preview).await,
            Err(RecordFileError::File(FileError::Missing))
        ));
        assert!(matches!(
            device
                .files
                .prepare(device.record, id, vec![0; 2 * 1024 * 1024 + 1], None),
            Err(FileError::TooLarge)
        ));
    }

    #[tokio::test]
    async fn a_refused_save_leaves_neither_row_nor_file() {
        let device = Device::new().await;
        for error in [
            ObjectError::PermissionDenied,
            ObjectError::NotFound,
            ObjectError::invalid("photos", "records.too_many", "Remove one first."),
            ObjectError::Conflict("records.duplicate_value"),
        ] {
            let mut attach = Attached {
                answers: vec![error],
                times: 0,
            };
            let mut pending = device.prepare();
            let refused = device.files.save(&mut pending, &mut attach).await;
            assert!(matches!(refused, Err(Unsaved::Refused(_))), "{refused:?}");
            // Another try gets the same answer, locked or not, and adds no
            // row for the file that is gone.
            let first = format!("{refused:?}");
            device.databases.suspend().await;
            let locked = device.files.save(&mut pending, &mut attach).await;
            device.databases.resume().await;
            let again = device.files.save(&mut pending, &mut attach).await;
            assert_eq!(
                [locked, again].map(|again| format!("{again:?}")),
                [&*first, &*first]
            );
            assert_eq!(attach.times, 1);
            assert!(device.on_disk().is_empty());
            assert_eq!(device.rows().await, 0);
        }
    }

    #[tokio::test]
    async fn a_lock_or_a_failure_between_sealing_and_saving_keeps_the_file_to_save_again() {
        let device = Device::new().await;
        // Locked before anything was sealed.
        device.databases.suspend().await;
        let mut pending = device.prepare();
        let id = pending.id();
        let mut attach = Attached {
            // The database closes once the file is sealed, then fails.
            answers: vec![
                ObjectError::Conflict("storage.workspace_locked"),
                ObjectError::Database(sqlx::Error::PoolClosed),
                ObjectError::VersionConflict,
            ],
            times: 0,
        };
        let error = kept(device.files.save(&mut pending, &mut attach).await);
        assert!(matches!(error, RecordFileError::File(FileError::Locked)));
        assert!(device.on_disk().is_empty());
        device.databases.resume().await;

        for _ in 0..3 {
            kept(device.files.save(&mut pending, &mut attach).await);
            // Sealed and safe, with no row, and the sweep leaves it.
            assert_eq!(device.on_disk(), [id.to_string(), format!("{id}.preview")]);
            assert_eq!(device.rows().await, 0);
            let swept = device.files.sweep(Markers::Forget).await.expect("sweep");
            assert_eq!(swept, Swept::default());
        }
        device
            .files
            .save(&mut pending, &mut attach)
            .await
            .expect("saved after the unlock");
        assert_eq!(attach.times, 4);
        assert_eq!(device.rows().await, 1);
        device.assert_reads(id).await;
    }

    #[tokio::test]
    async fn a_retry_after_a_save_that_was_made_adds_nothing() {
        let device = Device::new().await;
        let mut pending = device.prepare();
        let (id, key) = (pending.id(), pending.key.clone());
        let mut again = PendingFile {
            file: pending.file.clone(),
            key,
            stage: Stage::Sealed,
            _note: device.files.files.in_use().note(id),
        };
        device
            .files
            .save(&mut pending, &mut Attached::default())
            .await
            .expect("saved");
        let mut attach = Attached::default();
        let saved = device
            .files
            .save(&mut again, &mut attach)
            .await
            .expect("saved");
        assert_eq!(saved.id, id);
        assert_eq!(attach.times, 0, "the record was changed twice");
        assert_eq!(device.rows().await, 1);
        device.assert_reads(id).await;
    }

    #[tokio::test]
    async fn a_write_that_failed_half_way_is_done_again() {
        let device = Device::new().await;
        let mut pending = device.prepare();
        let id = pending.id();
        // Something in the preview's place stops the write after the
        // original went in.
        device.saved().await;
        let blocked = device
            .databases
            .files()
            .folder_for(device.workspace)
            .join(format!("{id}.preview"));
        std::fs::create_dir(&blocked).expect("blocked");
        kept(
            device
                .files
                .save(&mut pending, &mut Attached::default())
                .await,
        );
        std::fs::remove_dir(&blocked).expect("unblocked");
        // And an earlier try's original is in the way.
        std::fs::write(blocked.with_file_name(id.to_string()), "half").expect("half");
        device
            .files
            .save(&mut pending, &mut Attached::default())
            .await
            .expect("saved");
        device.assert_reads(id).await;
    }

    #[tokio::test]
    async fn a_crash_at_each_step_of_adding_leaves_the_file_whole_or_gone() {
        // After sealing, before the row's commit: no key was stored, so the
        // file goes.
        let mut device = Device::new().await;
        let mut attach = Attached {
            answers: vec![ObjectError::Invariant],
            times: 0,
        };
        let mut pending = device.prepare();
        kept(device.files.save(&mut pending, &mut attach).await);
        assert_eq!(device.on_disk().len(), 2);
        // Unfinished forms a crash left while writing.
        let folder = device.databases.files().folder_for(device.workspace);
        std::fs::write(folder.join(format!("{}.partial", Uuid::now_v7())), "x").expect("partial");
        std::fs::write(
            folder.join(format!("{}.preview.partial", Uuid::now_v7())),
            "x",
        )
        .expect("partial");
        // Not this store's, so left alone.
        std::fs::write(folder.join("notes.txt"), "x").expect("other");
        device.relaunch().await;
        let swept = device.files.sweep(Markers::Keep).await.expect("sweep");
        assert_eq!(swept.deleted, 3);
        assert_eq!(device.on_disk(), ["notes.txt"]);
        drop(pending);

        // After the commit: the file and its record are both there.
        let id = device.saved().await;
        device.relaunch().await;
        let swept = device.files.sweep(Markers::Keep).await.expect("sweep");
        assert_eq!(swept, Swept::default());
        device.assert_reads(id).await;
    }

    #[tokio::test]
    async fn erasing_deletes_the_file_after_the_commit_and_leaves_a_marker() {
        let device = Device::new().await;
        let kept = device.saved().await;
        let id = device.saved().await;
        // Not committed: nothing goes.
        let mut tx = device
            .files
            .store
            .begin(device.workspace)
            .await
            .expect("tx");
        assert_eq!(tx.erase_files(&[id]).await.expect("erased"), 1);
        drop(tx);
        device.assert_reads(id).await;
        // Undone within the transaction: nothing goes either.
        let mut tx = device
            .files
            .store
            .begin(device.workspace)
            .await
            .expect("tx");
        tx.savepoint().await.expect("savepoint");
        tx.erase_files(&[kept]).await.expect("erased");
        tx.rollback_to_savepoint().await.expect("rolled back");
        tx.release_savepoint().await.expect("released");
        assert_eq!(tx.erase_files(&[id]).await.expect("erased"), 1);
        assert_eq!(tx.erase_files(&[id]).await.expect("erased"), 0);
        tx.commit().await.expect("commit");
        device.assert_reads(kept).await;
        assert_eq!(
            device.on_disk(),
            [kept.to_string(), format!("{kept}.preview")]
        );
        let mut tx = device
            .files
            .store
            .begin(device.workspace)
            .await
            .expect("tx");
        let marker = tx.record_file(id).await.expect("row").expect("a marker");
        assert_eq!((marker.key, marker.sha256), (None, None));
        assert!(!tx
            .set_file_removed(id, None)
            .await
            .expect("an erased file cannot be put back"));
        tx.commit().await.expect("commit");
        assert!(matches!(
            device.files.read(id, FileVariant::Original).await,
            Err(RecordFileError::File(FileError::Missing))
        ));
    }

    #[tokio::test]
    async fn a_crash_while_erasing_is_finished_by_the_sweep() {
        let mut device = Device::new().await;
        let id = device.saved().await;
        // The key went, and the app ended before the file did.
        device.take_key(id).await;
        assert_eq!(device.on_disk().len(), 2);
        device.relaunch().await;
        let swept = device.files.sweep(Markers::Keep).await.expect("sweep");
        assert_eq!(swept.deleted, 1);
        assert!(device.on_disk().is_empty());
        assert_eq!(device.rows().await, 1, "its marker stays");

        // It ended between the original and the preview.
        let id = device.saved().await;
        device.take_key(id).await;
        let folder = device.databases.files().folder_for(device.workspace);
        std::fs::remove_file(folder.join(id.to_string())).expect("half gone");
        device.relaunch().await;
        device.files.sweep(Markers::Forget).await.expect("sweep");
        assert!(device.on_disk().is_empty());
        assert_eq!(device.rows().await, 0);
    }

    #[tokio::test]
    async fn markers_are_forgotten_only_without_a_backup_and_never_a_file() {
        let device = Device::new().await;
        let kept = device.saved().await;
        let erased = device.saved().await;
        device.take_key(erased).await;
        let swept = device.files.sweep(Markers::Keep).await.expect("sweep");
        assert_eq!((swept.forgotten, device.rows().await), (0, 2));
        let swept = device.files.sweep(Markers::Forget).await.expect("sweep");
        assert_eq!((swept.forgotten, device.rows().await), (1, 1));
        device.assert_reads(kept).await;
    }

    #[tokio::test]
    async fn a_file_whose_record_is_gone_is_erased() {
        let device = Device::new().await;
        let id = device.saved().await;
        let pool = device.databases.pool(device.workspace).await.expect("pool");
        // In the recycle bin it is kept.
        sqlx::query("UPDATE records SET deleted_at = '2000-01-01T00:00:00.000000Z'")
            .execute(&pool)
            .await
            .expect("deleted");
        device.files.sweep(Markers::Keep).await.expect("sweep");
        device.assert_reads(id).await;
        sqlx::query("DELETE FROM records")
            .execute(&pool)
            .await
            .expect("gone");
        let swept = device.files.sweep(Markers::Keep).await.expect("sweep");
        assert_eq!(swept.erased, 1);
        assert!(device.on_disk().is_empty());
        assert_eq!(device.rows().await, 1, "its marker stays");
    }

    #[tokio::test]
    async fn a_damaged_or_swapped_file_does_not_open() {
        let device = Device::new().await;
        let (first, second) = (device.saved().await, device.saved().await);
        let folder = device.databases.files().folder_for(device.workspace);
        std::fs::copy(
            folder.join(second.to_string()),
            folder.join(first.to_string()),
        )
        .expect("swapped");
        assert!(matches!(
            device.files.read(first, FileVariant::Original).await,
            Err(RecordFileError::File(FileError::Damaged))
        ));
        std::fs::remove_file(folder.join(second.to_string())).expect("lost");
        assert!(matches!(
            device.files.read(second, FileVariant::Original).await,
            Err(RecordFileError::File(FileError::Missing))
        ));
    }

    /// Saves a new file, or one sealed before the sweep, at one step.
    struct SaveAt {
        step: SweepStep,
        files: RecordFiles,
        pending: Mutex<Option<PendingFile>>,
    }

    #[async_trait]
    impl WatchSweep for SaveAt {
        async fn after(&self, step: SweepStep) {
            if step != self.step {
                return;
            }
            let pending = self.pending.lock().expect("pending").take();
            if let Some(mut pending) = pending {
                self.files
                    .save(&mut pending, &mut Attached::default())
                    .await
                    .expect("saved");
            }
        }
    }

    #[tokio::test]
    async fn a_file_saved_between_any_two_steps_of_the_sweep_is_kept() {
        for step in [SweepStep::Listed, SweepStep::Noted, SweepStep::RowsRead] {
            for sealed_before in [false, true] {
                let device = Device::new().await;
                let earlier = device.saved().await;
                let orphan = device.saved().await;
                device.take_key(orphan).await;
                let mut pending = device.prepare();
                let id = pending.id();
                if sealed_before {
                    let mut locked = Attached {
                        answers: vec![ObjectError::Conflict("storage.workspace_locked")],
                        times: 0,
                    };
                    kept(device.files.save(&mut pending, &mut locked).await);
                }
                let watch = SaveAt {
                    step,
                    files: device.files.clone(),
                    pending: Mutex::new(Some(pending)),
                };
                let swept = device
                    .files
                    .sweep_watched(Markers::Keep, &watch)
                    .await
                    .expect("sweep");
                assert_eq!(swept.deleted, 1, "{step:?} {sealed_before}");
                assert!(watch.pending.lock().expect("pending").is_none());
                for id in [earlier, id] {
                    device.assert_reads(id).await;
                }
            }
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_wipe_and_a_lock_wait_for_a_save_and_a_read_under_way() {
        /// Holds the save until told to go on.
        struct Held(Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>);
        #[async_trait]
        impl AttachFile for Held {
            async fn attach(
                &mut self,
                _: &mut dyn ObjectTx,
                _: &RecordFile,
            ) -> Result<(), ObjectError> {
                self.0.notify_one();
                self.1.notified().await;
                Ok(())
            }
        }
        for wipe in [false, true] {
            let device = Device::new().await;
            let (started, go) = (Arc::default(), Arc::default());
            let mut held = Held(Arc::clone(&started), Arc::clone(&go));
            let (files, mut pending) = (device.files.clone(), device.prepare());
            let id = pending.id();
            let save = tokio::spawn(async move { files.save(&mut pending, &mut held).await });
            started.notified().await;
            let (databases, workspace) = (device.databases.clone(), device.workspace);
            let closing = tokio::spawn(async move {
                match wipe {
                    true => databases.wipe(workspace).await.expect("wipe"),
                    false => databases.suspend().await,
                }
            });
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            assert!(!closing.is_finished(), "wipe: {wipe}");
            go.notify_one();
            save.await.expect("task").expect("saved");
            closing.await.expect("closing");
            let read = device.files.read(id, FileVariant::Original).await;
            if wipe {
                assert!(device.on_disk().is_empty());
                assert!(read.is_err());
            } else {
                assert!(matches!(
                    read,
                    Err(RecordFileError::File(FileError::Locked))
                ));
                assert!(matches!(
                    device.files.sweep(Markers::Keep).await,
                    Err(RecordFileError::Objects(ObjectError::Conflict(
                        "storage.workspace_locked"
                    )))
                ));
                device.databases.resume().await;
                device.assert_reads(id).await;
            }
        }
    }

    #[tokio::test]
    async fn only_refusals_known_to_be_final_delete_the_file() {
        let device = Device::new().await;
        for (error, kept) in [
            (ObjectError::Conflict("records.duplicate_value"), false),
            (ObjectError::Conflict("records.deleted"), false),
            (ObjectError::Conflict("records.master_deleted"), false),
            // Another try can pass.
            (ObjectError::Conflict("sync.lease_expired"), true),
            (ObjectError::Conflict("query.timeout"), true),
            (ObjectError::Conflict("records.definition_changed"), true),
            (ObjectError::Conflict("storage.key_unavailable"), true),
            (ObjectError::Conflict(FILES_UNAVAILABLE), true),
            (ObjectError::Conflict("records.a_code_added_later"), true),
        ] {
            let shown = error.to_string();
            let mut attach = Attached {
                answers: vec![error],
                times: 0,
            };
            let mut pending = device.prepare();
            let unsaved = device.files.save(&mut pending, &mut attach).await;
            assert_eq!(
                matches!(unsaved, Err(Unsaved::Kept(_))),
                kept,
                "{shown}: {unsaved:?}"
            );
            assert_eq!(device.on_disk().is_empty(), !kept, "{shown}");
            drop(pending);
            device.files.sweep(Markers::Keep).await.expect("sweep");
        }
    }

    /// Whoever asked for the save went away.
    #[tokio::test]
    async fn a_save_given_up_half_way_keeps_the_file_to_save_again() {
        struct Never;
        #[async_trait]
        impl AttachFile for Never {
            async fn attach(
                &mut self,
                _: &mut dyn ObjectTx,
                _: &RecordFile,
            ) -> Result<(), ObjectError> {
                std::future::pending().await
            }
        }
        for at_begin in [true, false] {
            let device = Device::new().await;
            let mut pending = device.prepare();
            let id = pending.id();
            let write = match at_begin {
                true => Some(device.databases.begin(device.workspace).await.expect("tx")),
                false => None,
            };
            let gone = tokio::time::timeout(
                std::time::Duration::from_millis(200),
                device.files.save(&mut pending, &mut Never),
            )
            .await;
            assert!(gone.is_err());
            drop(write);
            assert_eq!(device.on_disk().len(), 2, "at begin: {at_begin}");
            let swept = device.files.sweep(Markers::Forget).await.expect("sweep");
            assert_eq!(swept, Swept::default(), "at begin: {at_begin}");
            assert_eq!(device.on_disk().len(), 2);
            // The key and the content are still there to save.
            device
                .files
                .save(&mut pending, &mut Attached::default())
                .await
                .expect("saved");
            device.assert_reads(id).await;
        }
    }

    /// Another write holds the database for long, and a save waits for it
    /// inside the gate: the device locks in time all the same.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lock_ends_in_time_behind_a_long_write_and_a_waiting_save() {
        let device = Device::new().await;
        let long = device.databases.begin(device.workspace).await.expect("tx");
        let (files, mut pending) = (device.files.clone(), device.prepare());
        let save = tokio::spawn(async move {
            let unsaved = files.save(&mut pending, &mut Attached::default()).await;
            (pending, unsaved)
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let started = std::time::Instant::now();
        let databases = device.databases.clone();
        let lock = tokio::spawn(async move { databases.suspend().await });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(device.databases.pool(device.workspace).await.is_err());
        lock.await.expect("lock");
        let took = started.elapsed();
        assert!(took < std::time::Duration::from_millis(2_500), "{took:?}");
        drop(long);
        let (mut pending, unsaved) = save.await.expect("task");
        // It had its connection, so it may have finished; if not, it can be
        // tried again.
        assert!(!matches!(unsaved, Err(Unsaved::Refused(_))), "{unsaved:?}");
        device.databases.resume().await;
        let saved = device
            .files
            .save(&mut pending, &mut Attached::default())
            .await
            .expect("saved after the unlock");
        device.assert_reads(saved.id).await;
    }

    #[tokio::test]
    async fn files_that_wait_to_be_erased_are_found_by_index() {
        let device = Device::new().await;
        let pool = device.databases.pool(device.workspace).await.expect("pool");
        for read in [
            crate::store::sqlite::erase_removed_sql(),
            crate::store::sqlite::waiting_files_sql(),
        ] {
            let read = format!("EXPLAIN QUERY PLAN {read}");
            let mut query = sqlx::query_as::<_, (i64, i64, i64, String)>(&read)
                .bind(device.workspace.to_string())
                .bind("2000-01-01T00:00:00.000000Z");
            if read.contains("?3") {
                query = query.bind(10_i64);
            }
            let steps = query.fetch_all(&pool).await.expect("plan");
            let steps: Vec<String> = steps.into_iter().map(|(_, _, _, step)| step).collect();
            let plan = steps.join("; ");
            for index in [
                "record_files_removed_idx (tenant_id=? AND removed_at<?)",
                "record_files_field_idx (tenant_id=? AND field_id=?)",
            ] {
                assert!(plan.contains(index), "{plan}");
            }
            // What the bin holds is worked out once, not for each file.
            assert!(!plan.contains("CORRELATED LIST SUBQUERY"), "{plan}");
        }
    }
}
