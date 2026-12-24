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
//! A refusal deletes the file. Anything else, such as the device locking,
//! hands the file back to be saved again, since it may be the only copy.
//!
//! **Erasing** is the transaction's ([`ObjectTx::erase_files`] and the
//! purge): the key goes with the commit and the file after it.
//!
//! **The sweep** ([`RecordFiles::sweep`]) deletes the files no key opens.
//!
//! Nothing here checks who may read or change a record: the engine does,
//! before it calls. No field uses files yet (ADR 0055, slice 2).

use crate::{ObjectError, ObjectStore, ObjectTx};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_storage::files::{
    new_file_id, open, seal, EnteredFiles, FileError, FileKey, FileName, FileNote, FileStore,
    FileVariant,
};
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

/// A file on its way to its record. While it exists the sweep leaves its
/// file alone; dropping it gives the file up. Its `Debug` shows neither the
/// key nor the content.
pub struct PendingFile {
    file: RecordFile,
    key: FileKey,
    /// The content until it is sealed and on disk, and nothing after.
    content: Option<Content>,
    _note: FileNote,
}

struct Content {
    original: Vec<u8>,
    preview: Option<Vec<u8>>,
}

impl PendingFile {
    pub fn id(&self) -> Uuid {
        self.file.id
    }
}

impl std::fmt::Debug for PendingFile {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PendingFile")
            .field("id", &self.file.id)
            .field("sealed", &self.content.is_none())
            .finish_non_exhaustive()
    }
}

/// Why a file was not saved.
#[derive(Debug)]
pub enum Unsaved {
    /// A rule or a permission refused it. The file is deleted.
    Refused(ObjectError),
    /// The device locked, or storage failed: the file is kept, to be saved
    /// again.
    Kept {
        file: Box<PendingFile>,
        error: RecordFileError,
    },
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
        let too_large = |content: &[u8], variant: FileVariant| content.len() > variant.max_bytes();
        if too_large(&original, FileVariant::Original)
            || preview
                .as_ref()
                .is_some_and(|preview| too_large(preview, FileVariant::Preview))
        {
            return Err(FileError::TooLarge);
        }
        let id = new_file_id()?;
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
            content: Some(Content { original, preview }),
            _note: self.files.in_use().note(id),
        })
    }

    /// Saves a file with its record: the first time, and again with what
    /// [`Unsaved::Kept`] handed back. A save that was made although its
    /// answer was an error is found by the file's id, and nothing is added
    /// twice.
    pub async fn save(
        &self,
        mut pending: PendingFile,
        attach: &mut dyn AttachFile,
    ) -> Result<RecordFile, Unsaved> {
        let kept = |file: PendingFile, error: RecordFileError| Unsaved::Kept {
            file: Box::new(file),
            error,
        };
        // Once for the whole save, and before the database (ADR 0055 §3).
        let entered = match self.files.enter(self.workspace).await {
            Ok(entered) => entered,
            Err(error) => return Err(kept(pending, error.into())),
        };
        if let Err(error) = self.write(entered.as_ref(), &mut pending).await {
            return Err(kept(pending, error.into()));
        }
        match self.save_row(&pending.file, attach).await {
            Ok(file) => Ok(file),
            // Refused before anything was committed.
            Err((error, false)) if is_refusal(&error) => {
                if let Err(error) = entered.remove(pending.file.id).await {
                    tracing::warn!(code = error.code(), "a refused file is left for the sweep");
                }
                Err(Unsaved::Refused(error))
            }
            Err((error, _)) => Err(kept(pending, error.into())),
        }
    }

    /// Seals what is not on disk yet.
    async fn write(
        &self,
        entered: &dyn EnteredFiles,
        pending: &mut PendingFile,
    ) -> Result<(), FileError> {
        let Some(content) = &pending.content else {
            return Ok(());
        };
        let id = pending.file.id;
        // What an earlier try left, if it failed half way.
        entered.remove(id).await?;
        let parts = [
            (FileVariant::Original, Some(&content.original)),
            (FileVariant::Preview, content.preview.as_ref()),
        ];
        for (variant, content) in parts {
            if let Some(content) = content {
                let sealed = seal(&pending.key, self.name(id, variant), content)?;
                entered.put(id, variant, &sealed).await?;
            }
        }
        pending.content = None;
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
    /// gone (ADR 0055 §4). Run at each opening and once a day. A failure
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

/// Whether a save was refused for good, rather than failed. A version
/// conflict is not: the same save can pass on another try.
fn is_refusal(error: &ObjectError) -> bool {
    match error {
        ObjectError::NotFound
        | ObjectError::PermissionDenied
        | ObjectError::Validation(_)
        | ObjectError::Refused(..) => true,
        ObjectError::Conflict(code) => !code.starts_with("storage."),
        ObjectError::VersionConflict | ObjectError::Database(_) | ObjectError::Invariant => false,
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
            let pending = self.prepare();
            self.files
                .save(pending, &mut Attached::default())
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

    fn kept(unsaved: Result<RecordFile, Unsaved>) -> (PendingFile, RecordFileError) {
        match unsaved {
            Err(Unsaved::Kept { file, error }) => (*file, error),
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
        let pending = device
            .files
            .prepare(device.record, Uuid::now_v7(), b"original".to_vec(), None)
            .expect("prepared");
        let id = device
            .files
            .save(pending, &mut Attached::default())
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
            ObjectError::Conflict("records.some_rule"),
        ] {
            let mut attach = Attached {
                answers: vec![error],
                times: 0,
            };
            let refused = device.files.save(device.prepare(), &mut attach).await;
            assert!(matches!(refused, Err(Unsaved::Refused(_))), "{refused:?}");
            assert!(device.on_disk().is_empty());
            assert_eq!(device.rows().await, 0);
        }
    }

    #[tokio::test]
    async fn a_lock_or_a_failure_between_sealing_and_saving_keeps_the_file_to_save_again() {
        let device = Device::new().await;
        // Locked before anything was sealed.
        device.databases.suspend().await;
        let pending = device.prepare();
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
        let (pending, error) = kept(device.files.save(pending, &mut attach).await);
        assert!(matches!(error, RecordFileError::File(FileError::Locked)));
        assert!(device.on_disk().is_empty());
        device.databases.resume().await;

        let mut pending = pending;
        for _ in 0..3 {
            let (again, _) = kept(device.files.save(pending, &mut attach).await);
            // Sealed and safe, with no row, and the sweep leaves it.
            assert_eq!(device.on_disk(), [id.to_string(), format!("{id}.preview")]);
            assert_eq!(device.rows().await, 0);
            let swept = device.files.sweep(Markers::Forget).await.expect("sweep");
            assert_eq!(swept, Swept::default());
            pending = again;
        }
        device
            .files
            .save(pending, &mut attach)
            .await
            .expect("saved after the unlock");
        assert_eq!(attach.times, 4);
        assert_eq!(device.rows().await, 1);
        device.assert_reads(id).await;
    }

    #[tokio::test]
    async fn a_retry_after_a_save_that_was_made_adds_nothing() {
        let device = Device::new().await;
        let pending = device.prepare();
        let (id, key) = (pending.id(), pending.key.clone());
        let again = PendingFile {
            file: pending.file.clone(),
            key,
            content: None,
            _note: device.files.files.in_use().note(id),
        };
        device
            .files
            .save(pending, &mut Attached::default())
            .await
            .expect("saved");
        let mut attach = Attached::default();
        let saved = device.files.save(again, &mut attach).await.expect("saved");
        assert_eq!(saved.id, id);
        assert_eq!(attach.times, 0, "the record was changed twice");
        assert_eq!(device.rows().await, 1);
        device.assert_reads(id).await;
    }

    #[tokio::test]
    async fn a_write_that_failed_half_way_is_done_again() {
        let device = Device::new().await;
        let pending = device.prepare();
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
        let (pending, _) = kept(device.files.save(pending, &mut Attached::default()).await);
        std::fs::remove_dir(&blocked).expect("unblocked");
        // And an earlier try's original is in the way.
        std::fs::write(blocked.with_file_name(id.to_string()), "half").expect("half");
        device
            .files
            .save(pending, &mut Attached::default())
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
        let (pending, _) = kept(device.files.save(device.prepare(), &mut attach).await);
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
            if let Some(pending) = pending {
                self.files
                    .save(pending, &mut Attached::default())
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
                    pending = kept(device.files.save(pending, &mut locked).await).0;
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
            let (files, pending) = (device.files.clone(), device.prepare());
            let id = pending.id();
            let save = tokio::spawn(async move { files.save(pending, &mut held).await });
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
}
