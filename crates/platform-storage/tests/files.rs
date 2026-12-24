//! Sealed files beside a workspace's database (ADR 0055 §§3-5): what is on
//! disk, what a wipe, a lock and a launch do to it, and that nothing outside
//! the workspace's own folder is ever reached.

use async_trait::async_trait;
use platform_storage::files::{
    new_file_id, open, seal, FileError, FileKey, FileName, FileProtection, FileStore, FileVariant,
    SEALED_OVERHEAD,
};
use platform_storage::sqlite::{SqliteStoreError, SqliteTenantDatabases};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const CONTENT: &[u8] = b"what a camera saw";
const SOON: Duration = Duration::from_millis(50);
const LONG: Duration = Duration::from_secs(5);

struct Device {
    directory: tempfile::TempDir,
    databases: Arc<SqliteTenantDatabases>,
    workspace: Uuid,
}

impl Device {
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let databases = Arc::new(SqliteTenantDatabases::new(directory.path(), &[]));
        let workspace = Uuid::now_v7();
        databases.create(workspace).await.expect("workspace");
        Self {
            directory,
            databases,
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

    fn folder(&self) -> PathBuf {
        self.directory
            .path()
            .join(format!("{}.files", self.workspace))
    }

    /// Seals and keeps a file, and answers its id and key.
    async fn keep(&self) -> (Uuid, FileKey) {
        let id = new_file_id().expect("id");
        let key = FileKey::generate().expect("key");
        let entered = self
            .databases
            .files()
            .enter(self.workspace)
            .await
            .expect("entered");
        for variant in FileVariant::ALL {
            let sealed = seal(&key, self.name(id, variant), CONTENT).expect("sealed");
            entered.put(id, variant, &sealed).await.expect("kept");
        }
        (id, key)
    }

    async fn read(&self, id: Uuid) -> Result<Vec<u8>, FileError> {
        self.databases
            .files()
            .enter(self.workspace)
            .await?
            .get(id, FileVariant::Original)
            .await
    }
}

#[tokio::test]
async fn a_file_is_kept_sealed_in_the_workspaces_folder_under_its_id() {
    let device = Device::new().await;
    let (id, key) = device.keep().await;
    let mut names: Vec<String> = std::fs::read_dir(device.folder())
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .collect();
    names.sort();
    assert_eq!(names, [id.to_string(), format!("{id}.preview")]);
    let on_disk = std::fs::read(device.folder().join(id.to_string())).expect("file");
    assert_eq!(on_disk.len(), CONTENT.len() + SEALED_OVERHEAD);
    assert!(!on_disk
        .windows(CONTENT.len())
        .any(|window| window == CONTENT));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |path: &Path| std::fs::metadata(path).expect("mode").permissions().mode();
        assert_eq!(mode(&device.folder()) & 0o077, 0);
        assert_eq!(mode(&device.folder().join(id.to_string())) & 0o077, 0);
    }
    let sealed = device.read(id).await.expect("read");
    let name = device.name(id, FileVariant::Original);
    assert_eq!(open(&key, name, sealed).expect("opened"), CONTENT);
}

#[tokio::test]
async fn a_file_swapped_for_another_on_disk_does_not_open() {
    let device = Device::new().await;
    let (first, key) = device.keep().await;
    let (second, _) = device.keep().await;
    let path = |name: String| device.folder().join(name);
    // Another file, and the same file's preview, in the first one's place.
    for other in [second.to_string(), format!("{first}.preview")] {
        std::fs::copy(path(other), path(first.to_string())).expect("swapped");
        let sealed = device.read(first).await.expect("read");
        assert!(matches!(
            open(&key, device.name(first, FileVariant::Original), sealed),
            Err(FileError::Damaged)
        ));
    }
}

#[tokio::test]
async fn a_file_that_is_there_is_never_written_again() {
    let device = Device::new().await;
    let (id, _) = device.keep().await;
    let before = device.read(id).await.expect("read");
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    assert!(matches!(
        entered.put(id, FileVariant::Original, b"other").await,
        Err(FileError::Exists)
    ));
    assert!(matches!(
        entered
            .put(
                Uuid::now_v7(),
                FileVariant::Preview,
                &vec![0; FileVariant::Preview.max_bytes() + SEALED_OVERHEAD + 1]
            )
            .await,
        Err(FileError::TooLarge)
    ));
    drop(entered);
    assert_eq!(device.read(id).await.expect("read"), before);
}

#[cfg(unix)]
#[tokio::test]
async fn links_are_refused_and_what_they_point_to_is_untouched() {
    use std::os::unix::fs::symlink;
    let device = Device::new().await;
    let outside = tempfile::tempdir().expect("outside");
    let secret = outside.path().join("secret");
    std::fs::write(&secret, "not a workspace file").expect("secret");
    let (kept, _) = device.keep().await;

    // A link where a file should be: not read, and erased without what it
    // points to.
    let id = Uuid::now_v7();
    symlink(&secret, device.folder().join(id.to_string())).expect("link");
    assert!(matches!(device.read(id).await, Err(FileError::NotAFile)));
    // A link where a file's unfinished form goes is replaced, not written
    // through.
    let written = Uuid::now_v7();
    symlink(&secret, device.folder().join(format!("{written}.partial"))).expect("link");
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    entered
        .put(written, FileVariant::Original, b"sealed")
        .await
        .expect("put");
    entered.remove(id).await.expect("removed");
    drop(entered);
    assert!(std::fs::symlink_metadata(device.folder().join(id.to_string())).is_err());
    assert_eq!(
        std::fs::read_to_string(&secret).expect("secret"),
        "not a workspace file"
    );

    // A link where the folder should be: nothing is written, read or listed
    // through it, and a wipe takes the link only.
    let moved = outside.path().join("moved");
    std::fs::rename(device.folder(), &moved).expect("moved");
    symlink(&moved, device.folder()).expect("link");
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    assert!(matches!(
        entered.get(kept, FileVariant::Original).await,
        Err(FileError::NotAFile)
    ));
    assert!(matches!(
        entered
            .put(Uuid::now_v7(), FileVariant::Original, b"sealed")
            .await,
        Err(FileError::NotAFile)
    ));
    assert!(matches!(entered.list().await, Err(FileError::NotAFile)));
    assert!(matches!(
        entered.remove(kept).await,
        Err(FileError::NotAFile)
    ));
    drop(entered);
    device.databases.wipe(device.workspace).await.expect("wipe");
    assert!(std::fs::symlink_metadata(device.folder()).is_err());
    assert!(moved.join(kept.to_string()).is_file());
}

/// A platform whose protection can fail.
#[derive(Default)]
struct Protection {
    works: AtomicBool,
    asked: AtomicUsize,
}

#[async_trait]
impl FileProtection for Protection {
    async fn protect(&self, folder: &Path) -> bool {
        assert!(folder.is_dir(), "the folder is there to protect");
        assert_eq!(
            std::fs::read_dir(folder).expect("folder").count(),
            0,
            "asked before the first file"
        );
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.works.load(Ordering::SeqCst)
    }
}

#[tokio::test]
async fn nothing_is_written_until_the_folder_is_protected() {
    let device = Device::new().await;
    let protection = Arc::new(Protection::default());
    device.databases.files().set_protection(protection.clone());
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    let id = Uuid::now_v7();
    assert!(matches!(
        entered.put(id, FileVariant::Original, b"sealed").await,
        Err(FileError::Unprotected)
    ));
    assert!(entered.list().await.expect("list").is_empty());

    // Checked again after a failure, then once for all files.
    protection.works.store(true, Ordering::SeqCst);
    for id in [id, Uuid::now_v7()] {
        entered
            .put(id, FileVariant::Original, b"sealed")
            .await
            .expect("put");
    }
    assert_eq!(protection.asked.load(Ordering::SeqCst), 2);
    drop(entered);

    // A workspace made again after a wipe has a new folder to protect.
    device.databases.wipe(device.workspace).await.expect("wipe");
    device
        .databases
        .create(device.workspace)
        .await
        .expect("workspace");
    device.keep().await;
    assert_eq!(protection.asked.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_wipe_deletes_the_folder_and_no_file_goes_there_after_it() {
    let device = Device::new().await;
    let other = Uuid::now_v7();
    device.databases.create(other).await.expect("other");
    device.keep().await;
    let others = device
        .databases
        .files()
        .enter(other)
        .await
        .expect("entered");
    let kept = Uuid::now_v7();
    others
        .put(kept, FileVariant::Original, b"sealed")
        .await
        .expect("put");

    // Another workspace's gate does not hold it back.
    tokio::time::timeout(LONG, device.databases.wipe(device.workspace))
        .await
        .expect("the wipe waited for another workspace")
        .expect("wipe");
    assert!(!device.folder().exists());
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    assert!(matches!(
        entered
            .put(Uuid::now_v7(), FileVariant::Original, b"sealed")
            .await,
        Err(FileError::NoWorkspace)
    ));
    assert!(!device.folder().exists());
    others
        .get(kept, FileVariant::Original)
        .await
        .expect("the other workspace keeps its files");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wipe_waits_for_a_file_being_written_or_read() {
    let device = Device::new().await;
    let (id, _) = device.keep().await;
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    let databases = device.databases.clone();
    let workspace = device.workspace;
    let wipe = tokio::spawn(async move { databases.wipe(workspace).await });
    tokio::time::sleep(SOON).await;
    assert!(!wipe.is_finished(), "the wipe did not wait");
    // Whoever is inside finishes, database included.
    entered.get(id, FileVariant::Original).await.expect("read");
    entered
        .put(Uuid::now_v7(), FileVariant::Original, b"sealed")
        .await
        .expect("written");
    let tx = tokio::time::timeout(LONG, device.databases.begin(device.workspace))
        .await
        .expect("the wipe holds the databases while it waits for the gate")
        .expect("transaction");
    tx.commit().await.expect("commit");
    drop(entered);
    tokio::time::timeout(LONG, wipe)
        .await
        .expect("the wipe never ended")
        .expect("task")
        .expect("wipe");
    assert!(!device.folder().exists());
    assert!(!device.databases.path_for(device.workspace).exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lock_waits_for_a_file_being_written_and_lets_no_other_start() {
    let device = Device::new().await;
    let (id, _) = device.keep().await;
    let entered = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    let databases = device.databases.clone();
    let lock = tokio::spawn(async move { databases.suspend().await });
    tokio::time::sleep(SOON).await;
    assert!(!lock.is_finished(), "the lock did not wait");
    entered
        .put(Uuid::now_v7(), FileVariant::Original, b"sealed")
        .await
        .expect("written");
    // Someone who comes now waits, and is refused rather than let in.
    let databases = device.databases.clone();
    let workspace = device.workspace;
    let late = tokio::spawn(async move { databases.files().enter(workspace).await.map(|_| ()) });
    let tx = device
        .databases
        .begin(device.workspace)
        .await
        .expect("the save under way still has its database");
    tx.commit().await.expect("commit");
    drop(entered);
    tokio::time::timeout(LONG, lock)
        .await
        .expect("the lock never ended")
        .expect("lock");
    assert!(matches!(late.await.expect("late"), Err(FileError::Locked)));
    assert!(matches!(device.read(id).await, Err(FileError::Locked)));
    // A workspace whose gate nobody used before the lock is closed too.
    assert!(matches!(
        device.databases.files().enter(Uuid::now_v7()).await,
        Err(FileError::Locked)
    ));

    device.databases.resume().await;
    device.read(id).await.expect("read after the unlock");
}

#[tokio::test]
async fn a_wipe_goes_on_when_a_file_is_held_for_ever() {
    let device = Device::new().await;
    device.keep().await;
    let stuck = device
        .databases
        .files()
        .enter(device.workspace)
        .await
        .expect("entered");
    device.databases.wipe(device.workspace).await.expect("wipe");
    assert!(!device.folder().exists());
    assert!(matches!(
        stuck
            .put(Uuid::now_v7(), FileVariant::Original, b"sealed")
            .await,
        Err(FileError::NoWorkspace)
    ));
}

#[tokio::test]
async fn a_launch_deletes_only_folders_whose_workspace_is_gone() {
    let device = Device::new().await;
    // Known and with its database; known without it; with a database the
    // list lacks; and one a wipe that was cut short left.
    device.keep().await;
    let listed = Uuid::now_v7();
    let unlisted = Uuid::now_v7();
    device.databases.create(unlisted).await.expect("unlisted");
    let left = Uuid::now_v7();
    let folder = |name: String| device.directory.path().join(name);
    for workspace in [listed, unlisted, left] {
        let folder = folder(format!("{workspace}.files"));
        std::fs::create_dir(&folder).expect("folder");
        std::fs::write(folder.join(Uuid::now_v7().to_string()), "sealed").expect("file");
    }
    // Not this store's.
    std::fs::create_dir(folder("notes.files".into())).expect("folder");
    std::fs::create_dir(folder(left.simple().to_string())).expect("folder");

    let removed = device
        .databases
        .files()
        .remove_abandoned(&[device.workspace, listed])
        .await;
    assert_eq!(removed, 1);
    assert!(!folder(format!("{left}.files")).exists());
    for kept in [
        format!("{}.files", device.workspace),
        format!("{listed}.files"),
        format!("{unlisted}.files"),
        "notes.files".into(),
        left.simple().to_string(),
    ] {
        assert!(folder(kept.clone()).is_dir(), "{kept}");
    }
}

/// A wipe that ends after each thing it deletes is finished by the next.
#[tokio::test]
async fn a_wipe_cut_short_is_finished_by_the_next_launch() {
    let device = Device::new().await;
    device.keep().await;
    // It ended after the database went, before the folder did.
    device.databases.close_all().await;
    std::fs::remove_file(device.databases.path_for(device.workspace)).expect("database");
    let next = SqliteTenantDatabases::new(device.directory.path(), &[]);
    assert_eq!(next.files().remove_abandoned(&[]).await, 1);
    assert!(!device.folder().exists());
}

#[test]
fn errors_name_no_path_and_have_stable_codes() {
    let error = FileError::from(std::io::Error::other("x"));
    assert_eq!(error.to_string(), "the file could not be read or written");
    assert_eq!(error.code(), "files.storage_failed");
    assert_eq!(FileError::Locked.code(), "storage.workspace_locked");
    assert_eq!(
        SqliteStoreError::FilesNotCopied.to_string(),
        "the workspace's files are not part of the copy"
    );
}
