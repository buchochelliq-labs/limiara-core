//! Sealed files in a folder beside a workspace's database: the file port's
//! first adapter (ADR 0055 §§3-4).
//!
//! A workspace's files are in `<directory>/<workspace id>.files/`, named by
//! their random ids: `<id>` for the original, `<id>.preview` for the
//! preview, and `.partial` after either while it is written. Every path is
//! built from parsed ids, so no text a caller supplies reaches the file
//! system. The folder must be a real one and each file a plain file: a link
//! in either place is refused, not followed.
//!
//! A file is written under its partial name, flushed, renamed, and the
//! folder flushed, before [`EnteredFiles::put`] returns.

use super::{EnteredFiles, FileError, FileStore, FileVariant, FilesInUse, SEALED_OVERHEAD};
use async_trait::async_trait;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;
use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock};
use tokio::time::Instant;
use uuid::Uuid;

const FOLDER_SUFFIX: &str = ".files";
const PREVIEW_SUFFIX: &str = ".preview";
const PARTIAL_SUFFIX: &str = ".partial";

/// How long the clean-up at launch waits in all for those inside a gate,
/// though nobody should be.
const ABANDONED_WAIT: Duration = Duration::from_secs(2);

/// The platform's protection of a folder's files while the device is locked
/// (ADR 0024, "On the phone").
#[async_trait]
pub trait FileProtection: Send + Sync {
    /// Gives `folder`, which exists, complete file protection, and checks
    /// that a new file in it takes it. False if it could not, or the check
    /// failed: nothing is then written there.
    async fn protect(&self, folder: &Path) -> bool;
}

/// Sealed files on this device's disk. Clones share everything.
#[derive(Clone)]
pub struct DiskFiles(Arc<Disk>);

struct Disk {
    directory: PathBuf,
    /// One gate per workspace, made on first use. Ordered, so that whoever
    /// takes several takes them in one order.
    gates: Mutex<BTreeMap<Uuid, Arc<RwLock<()>>>>,
    /// Set before the gates are taken alone and read inside one, so nobody
    /// who enters later works on files being closed.
    suspended: AtomicBool,
    in_use: FilesInUse,
    protection: OnceLock<Arc<dyn FileProtection>>,
    /// What this process knows of each workspace's folder.
    folders: Mutex<HashMap<Uuid, FolderNote>>,
}

/// One workspace's folder, as this process left it.
#[derive(Clone, Default)]
struct FolderNote {
    /// Counts the folders made and deleted, so that what was found of one
    /// is never taken for the next.
    made: u64,
    /// It was protected and checked.
    protected: bool,
    /// Held while it is protected: one at a time.
    protecting: Arc<tokio::sync::Mutex<()>>,
}

/// A step of writing one file, for the tests that stop after each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteStep {
    Created,
    Written,
    Flushed,
    Renamed,
}

impl DiskFiles {
    /// Files beside the databases in `directory`.
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self(Arc::new(Disk {
            directory,
            gates: Mutex::default(),
            suspended: AtomicBool::new(false),
            in_use: FilesInUse::default(),
            protection: OnceLock::new(),
            folders: Mutex::default(),
        }))
    }

    /// Sets how folders are protected, once, before the first file. On iOS
    /// nothing is written without it.
    pub fn set_protection(&self, protection: Arc<dyn FileProtection>) {
        let _ = self.0.protection.set(protection);
    }

    /// [`FileStore::enter`] without waiting: `None` when the workspace's
    /// files are being closed or wiped, or the device is locked.
    pub(crate) fn try_enter(&self, workspace: Uuid) -> Option<EnteredDisk> {
        let inside = self.gate(workspace).try_read_owned().ok()?;
        (!self.0.suspended.load(Ordering::SeqCst)).then(|| self.entered(workspace, inside))
    }

    /// Deletes the files of `ids` now if nothing is closing them; whatever
    /// is left, the sweep deletes. Their keys must be gone and committed.
    /// Never waits, so it is safe wherever the caller stands.
    pub fn remove_erased(&self, workspace: Uuid, ids: &[Uuid]) {
        if ids.is_empty() {
            return;
        }
        let Some(entered) = self.try_enter(workspace) else {
            return;
        };
        for id in ids {
            if let Err(error) = entered.remove_file(*id) {
                tracing::warn!(code = error.code(), "an erased file is left for the sweep");
            }
        }
    }

    fn entered(&self, workspace: Uuid, inside: OwnedRwLockReadGuard<()>) -> EnteredDisk {
        EnteredDisk {
            disk: self.0.clone(),
            workspace,
            _inside: inside,
        }
    }

    fn gate(&self, workspace: Uuid) -> Arc<RwLock<()>> {
        self.0
            .gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(workspace)
            .or_default()
            .clone()
    }

    /// The workspace's gate, alone; `None` once `deadline` has passed. The
    /// caller then goes on without it.
    pub(crate) async fn alone(
        &self,
        workspace: Uuid,
        deadline: Instant,
    ) -> Option<OwnedRwLockWriteGuard<()>> {
        alone(self.gate(workspace), deadline).await
    }

    /// Nobody gets past a gate from now on until [`resume`](Self::resume).
    pub(crate) fn suspend(&self) {
        self.0.suspended.store(true, Ordering::SeqCst);
    }

    /// Every gate, alone, to close all files; those had by `deadline`.
    pub(crate) async fn all_alone(&self, deadline: Instant) -> Vec<OwnedRwLockWriteGuard<()>> {
        // A gate made after this list is one whose user sees the mark.
        let gates: Vec<_> = self
            .0
            .gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        let mut held = Vec::with_capacity(gates.len());
        for gate in gates {
            held.extend(alone(gate, deadline).await);
        }
        held
    }

    pub(crate) fn resume(&self) {
        self.0.suspended.store(false, Ordering::SeqCst);
    }

    /// The folder of a workspace's files, from its parsed id only.
    pub fn folder_for(&self, workspace: Uuid) -> PathBuf {
        self.0.folder(workspace)
    }

    /// Deletes a workspace's folder with all it holds. The caller holds the
    /// gate alone.
    pub(crate) fn delete_folder(&self, workspace: Uuid) -> std::io::Result<()> {
        self.0.with_note(workspace, FolderNote::another);
        let folder = self.0.folder(workspace);
        let kind = match std::fs::symlink_metadata(&folder) {
            Ok(found) => found.file_type(),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if kind.is_dir() {
            std::fs::remove_dir_all(&folder)
        } else {
            // A link, say: it goes, and what it points to stays.
            std::fs::remove_file(&folder)
        }
    }

    /// Deletes the folders whose workspace is neither in `known` nor has a
    /// database: what a wipe that was cut short left. Called at launch, with
    /// the device's own list of workspaces, and never without it. Answers
    /// how many went.
    pub async fn remove_abandoned(&self, known: &[Uuid]) -> usize {
        let Ok(entries) = std::fs::read_dir(&self.0.directory) else {
            return 0;
        };
        let abandoned: Vec<Uuid> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| parsed_id(entry.file_name().to_str()?.strip_suffix(FOLDER_SUFFIX)?))
            .filter(|workspace| !known.contains(workspace))
            .collect();
        let mut removed = 0;
        let deadline = Instant::now() + ABANDONED_WAIT;
        for workspace in abandoned {
            let Some(_alone) = self.alone(workspace, deadline).await else {
                continue;
            };
            // Only a certain answer counts: a database that cannot be looked
            // for is one that may be there.
            if !matches!(self.0.database(workspace).try_exists(), Ok(false)) {
                continue;
            }
            match self.delete_folder(workspace) {
                Ok(()) => removed += 1,
                Err(error) => {
                    tracing::warn!(kind = %error.kind(), "an abandoned folder could not be deleted");
                }
            }
        }
        removed
    }
}

impl FolderNote {
    /// The folder is a new one, or gone.
    fn another(&mut self) {
        self.made += 1;
        self.protected = false;
    }
}

async fn alone(gate: Arc<RwLock<()>>, deadline: Instant) -> Option<OwnedRwLockWriteGuard<()>> {
    let held = tokio::time::timeout_at(deadline, gate.write_owned()).await;
    if held.is_err() {
        tracing::warn!("workspace files are closed while one is still in use");
    }
    held.ok()
}

#[async_trait]
impl FileStore for DiskFiles {
    async fn enter(&self, workspace: Uuid) -> Result<Box<dyn EnteredFiles>, FileError> {
        let inside = self.gate(workspace).read_owned().await;
        if self.0.suspended.load(Ordering::SeqCst) {
            return Err(FileError::Locked);
        }
        Ok(Box::new(self.entered(workspace, inside)))
    }

    fn in_use(&self) -> &FilesInUse {
        &self.0.in_use
    }
}

impl Disk {
    fn folder(&self, workspace: Uuid) -> PathBuf {
        self.directory
            .join(format!("{}{FOLDER_SUFFIX}", workspace.as_hyphenated()))
    }

    fn database(&self, workspace: Uuid) -> PathBuf {
        self.directory
            .join(format!("{}.sqlite", workspace.as_hyphenated()))
    }

    fn with_note<T>(&self, workspace: Uuid, use_it: impl FnOnce(&mut FolderNote) -> T) -> T {
        use_it(
            self.folders
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(workspace)
                .or_default(),
        )
    }
}

/// A workspace's folder, inside its gate.
pub(crate) struct EnteredDisk {
    disk: Arc<Disk>,
    workspace: Uuid,
    _inside: OwnedRwLockReadGuard<()>,
}

impl EnteredDisk {
    /// The folder if it is there, and a real one.
    fn folder(&self) -> Result<Option<PathBuf>, FileError> {
        let folder = self.disk.folder(self.workspace);
        match std::fs::symlink_metadata(&folder) {
            Ok(found) if found.is_dir() => Ok(Some(folder)),
            Ok(_) => Err(FileError::NotAFile),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// The folder, made if needed, and protected before its first file.
    async fn folder_to_write(&self) -> Result<PathBuf, FileError> {
        loop {
            // After a wipe there is no database, and nothing may start a
            // folder for one.
            if !self.disk.database(self.workspace).is_file() {
                return Err(FileError::NoWorkspace);
            }
            let folder = self.folder_made()?;
            let note = |disk: &Disk| disk.with_note(self.workspace, |note| note.clone());
            let turn = note(&self.disk).protecting;
            if note(&self.disk).protected {
                return Ok(folder);
            }
            // One at a time: others wait here, and find it done.
            let _turn = turn.lock().await;
            let FolderNote {
                made, protected, ..
            } = note(&self.disk);
            if protected {
                return Ok(folder);
            }
            // Also when it was there already: whoever made it may have
            // failed before this.
            sync_folder(&self.disk.directory)?;
            let protected = match self.disk.protection.get() {
                Some(protection) => protection.protect(&folder).await,
                // Only a phone has a protection to miss.
                None => !cfg!(target_os = "ios"),
            };
            if !protected {
                return Err(FileError::Unprotected);
            }
            let same = self.disk.with_note(self.workspace, |note| {
                note.protected = note.made == made;
                note.protected
            });
            if same {
                return Ok(folder);
            }
            // It was wiped, or made again, meanwhile: from the start.
        }
    }

    /// The folder, made if it is not there. One that is made is noted as
    /// new before anyone can see it.
    fn folder_made(&self) -> Result<PathBuf, FileError> {
        if let Some(folder) = self.folder()? {
            return Ok(folder);
        }
        let folder = self.disk.folder(self.workspace);
        let mut builder = DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        self.disk.with_note(self.workspace, |note| {
            match builder.create(&folder) {
                Ok(()) => note.another(),
                // Another file's write made it.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            Ok(())
        })?;
        self.folder()?.ok_or(FileError::NotAFile)
    }

    fn remove_file(&self, id: Uuid) -> Result<(), FileError> {
        let Some(folder) = self.folder()? else {
            return Ok(());
        };
        let mut failed = None;
        for variant in FileVariant::ALL {
            let name = file_name(id, variant);
            for name in [format!("{name}{PARTIAL_SUFFIX}"), name] {
                match std::fs::remove_file(folder.join(name)) {
                    Ok(()) => {}
                    Err(error) if error.kind() == ErrorKind::NotFound => {}
                    Err(error) => {
                        failed.get_or_insert(error);
                    }
                }
            }
        }
        failed.map_or(Ok(()), |error| Err(error.into()))
    }
}

#[async_trait]
impl EnteredFiles for EnteredDisk {
    async fn put(&self, id: Uuid, variant: FileVariant, sealed: &[u8]) -> Result<(), FileError> {
        if sealed.len() > variant.max_bytes() + SEALED_OVERHEAD {
            return Err(FileError::TooLarge);
        }
        let folder = self.folder_to_write().await?;
        write_new(&folder, &file_name(id, variant), sealed, &|_| {})
    }

    async fn get(&self, id: Uuid, variant: FileVariant) -> Result<Vec<u8>, FileError> {
        let folder = self.folder()?.ok_or(FileError::Missing)?;
        read_plain(
            &folder.join(file_name(id, variant)),
            variant.max_bytes() + SEALED_OVERHEAD,
        )
    }

    async fn remove(&self, id: Uuid) -> Result<(), FileError> {
        self.remove_file(id)
    }

    async fn list(&self) -> Result<Vec<Uuid>, FileError> {
        let Some(folder) = self.folder()? else {
            return Ok(Vec::new());
        };
        let mut ids = BTreeSet::new();
        for entry in std::fs::read_dir(folder)? {
            ids.extend(entry?.file_name().to_str().and_then(id_in_name));
        }
        Ok(ids.into_iter().collect())
    }
}

fn file_name(id: Uuid, variant: FileVariant) -> String {
    let id = id.as_hyphenated();
    match variant {
        FileVariant::Original => id.to_string(),
        FileVariant::Preview => format!("{id}{PREVIEW_SUFFIX}"),
    }
}

/// The id in a name this store gave, whole or partial.
fn id_in_name(name: &str) -> Option<Uuid> {
    let name = name.strip_suffix(PARTIAL_SUFFIX).unwrap_or(name);
    parsed_id(name.strip_suffix(PREVIEW_SUFFIX).unwrap_or(name))
}

/// An id written exactly as this store writes one.
fn parsed_id(text: &str) -> Option<Uuid> {
    Uuid::parse_str(text)
        .ok()
        .filter(|id| id.as_hyphenated().to_string() == text)
}

/// Writes `bytes` as `name` in `folder`: to a partial file, flushed,
/// renamed, and the folder flushed. On an error nothing is left under
/// either name.
fn write_new(
    folder: &Path,
    name: &str,
    bytes: &[u8],
    reached: &dyn Fn(WriteStep),
) -> Result<(), FileError> {
    let target = folder.join(name);
    match std::fs::symlink_metadata(&target) {
        Ok(_) => return Err(FileError::Exists),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let partial = folder.join(format!("{name}{PARTIAL_SUFFIX}"));
    // Left by a write that failed and could not tidy up.
    match std::fs::remove_file(&partial) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let written = (|| {
        let mut options = OpenOptions::new();
        // Only ever a new file: a link in its place is not followed.
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&partial)?;
        reached(WriteStep::Created);
        file.write_all(bytes)?;
        reached(WriteStep::Written);
        file.sync_all()?;
        drop(file);
        reached(WriteStep::Flushed);
        std::fs::rename(&partial, &target)?;
        reached(WriteStep::Renamed);
        sync_folder(folder)
    })();
    written.map_err(|error: std::io::Error| {
        let _ = std::fs::remove_file(&partial);
        let _ = std::fs::remove_file(&target);
        error.into()
    })
}

/// Reads a plain file of at most `limit` bytes; one that is larger is not
/// one this store wrote.
fn read_plain(path: &Path, limit: usize) -> Result<Vec<u8>, FileError> {
    let missing = |error: std::io::Error| match error.kind() {
        ErrorKind::NotFound => FileError::Missing,
        _ => error.into(),
    };
    if !std::fs::symlink_metadata(path).map_err(missing)?.is_file() {
        return Err(FileError::NotAFile);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    // Refused by the system too, should a link or a pipe have taken its
    // place since.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options.open(path).map_err(missing)?;
    let found = file.metadata()?;
    if !found.is_file() {
        return Err(FileError::NotAFile);
    }
    let limit = limit as u64;
    if found.len() > limit {
        return Err(FileError::Damaged);
    }
    let mut bytes = Vec::with_capacity(found.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Flushes a folder, so a name made in it survives a power cut. Windows
/// cannot open one for that.
fn sync_folder(folder: &Path) -> std::io::Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    File::open(folder)?.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    /// The app ends at each step of writing a file: what is left is either
    /// nothing under the file's name or the whole file, and always something
    /// the sweep's list names.
    #[tokio::test]
    async fn a_crash_while_writing_never_leaves_part_of_a_file_under_its_name() {
        for step in [
            WriteStep::Created,
            WriteStep::Written,
            WriteStep::Flushed,
            WriteStep::Renamed,
        ] {
            let directory = tempfile::tempdir().expect("dir");
            let files = DiskFiles::new(directory.path().to_owned());
            let workspace = Uuid::now_v7();
            let folder = files.folder_for(workspace);
            std::fs::create_dir(&folder).expect("folder");
            let id = Uuid::now_v7();
            let name = file_name(id, FileVariant::Original);
            let crashed = catch_unwind(AssertUnwindSafe(|| {
                write_new(&folder, &name, b"sealed bytes", &|reached| {
                    if reached == step {
                        std::panic::panic_any("the app ended");
                    }
                })
            }));
            assert!(crashed.is_err(), "{step:?} is a step of writing");

            // The next launch.
            let files = DiskFiles::new(directory.path().to_owned());
            let entered = files.enter(workspace).await.expect("entered");
            let read = entered.get(id, FileVariant::Original).await;
            if step == WriteStep::Renamed {
                assert_eq!(read.expect("whole"), b"sealed bytes");
            } else {
                assert!(matches!(read, Err(FileError::Missing)), "{step:?}");
            }
            assert_eq!(entered.list().await.expect("list"), [id], "{step:?}");
            entered.remove(id).await.expect("removed");
            assert!(entered.list().await.expect("list").is_empty());
            assert_eq!(std::fs::read_dir(&folder).expect("folder").count(), 0);
        }
    }

    #[test]
    fn only_names_this_store_gives_are_its_files() {
        let id = Uuid::now_v7();
        for name in ["", ".preview", ".partial", ".preview.partial"] {
            assert_eq!(id_in_name(&format!("{id}{name}")), Some(id));
        }
        for name in [
            id.simple().to_string(),
            id.to_string().to_uppercase(),
            format!("{{{id}}}"),
            format!("{id}.jpg"),
            format!("{id}.partial.preview"),
            format!(".{id}"),
            ".protection-check".into(),
            "..".into(),
        ] {
            assert_eq!(id_in_name(&name), None, "{name}");
        }
    }
}
