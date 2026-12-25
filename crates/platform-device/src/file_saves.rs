//! The images on their way to the open local workspace's records (ADR 0055
//! §4).
//!
//! An image can be the only copy there is, so it belongs to the app and not
//! to the request that brought it: from the moment it is accepted it is kept
//! here, with the sweep's note, until its save is over. A page that goes
//! away, a phone that locks or a workspace that closes ends the request and
//! never the image. What could not be saved is tried again as the workspace
//! opens, at each unlock and about once an hour.
//!
//! Everything is saved through the open workspace's own files. Another
//! handle on the same folder keeps notes of its own, which the sweep would
//! not see.
//!
//! An image that waits is only in memory, or on disk under a key that is
//! only in memory: it is lost if the app ends first, as ADR 0055 §7 accepts.

use async_trait::async_trait;
use platform_objects::file_fields::Unprepared;
use platform_objects::record_files::{
    FileError, FileVariant, RecordFile, RecordFileError, RecordFiles, Unsaved,
};
use platform_objects::{
    CleanImage, FileDetails, FileSave, FileTarget, ImageRefused, MutationContext, ObjectService,
};
use platform_objects_http::{FileKeeper, NotAdded, SignatureUpload};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use tokio::task::JoinHandle;
use uuid::Uuid;

/// The most images that wait at a time.
const WAITING_MAX: usize = 20;

/// How long a workspace that closes waits for the saves under way. One cut
/// short keeps its image.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// Decodes a signature's image and makes it again (ADR 0055 §6). What it is
/// given is untrusted.
pub trait SignatureImages: Send + Sync {
    fn clean(&self, image: &[u8]) -> Result<CleanImage, ImageRefused>;
}

struct Waiting {
    workspace: Uuid,
    file: Uuid,
    /// Locked through each try, so two never run at once.
    save: tokio::sync::Mutex<FileSave>,
}

#[derive(Default)]
struct State {
    /// The open workspace and its files.
    open: Option<(Uuid, RecordFiles)>,
    /// In the order they came, those of a closed workspace too.
    waiting: Vec<Arc<Waiting>>,
    tasks: Vec<JoinHandle<()>>,
}

/// The app's one keeper of images on their way.
pub(crate) struct FileSaves {
    state: Mutex<State>,
    signatures: OnceLock<Arc<dyn SignatureImages>>,
    /// The workspace changed since its last automatic backup.
    changed: Arc<AtomicBool>,
}

impl FileSaves {
    pub(crate) fn new(changed: Arc<AtomicBool>) -> Self {
        Self {
            state: Mutex::default(),
            signatures: OnceLock::new(),
            changed,
        }
    }

    pub(crate) fn set_signature_images(&self, images: Arc<dyn SignatureImages>) {
        let _ = self.signatures.set(images);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The workspace opened: what waited for it is tried again.
    pub(crate) fn open(self: &Arc<Self>, workspace: Uuid, files: RecordFiles) {
        self.state().open = Some((workspace, files));
        self.retry();
    }

    /// The workspace is closing: no save starts, and none is left when this
    /// answers. Those not finished keep their images.
    pub(crate) async fn close(&self) {
        let tasks = {
            let mut state = self.state();
            state.open = None;
            std::mem::take(&mut state.tasks)
        };
        let until = tokio::time::Instant::now() + CLOSE_WAIT;
        for mut task in tasks {
            if tokio::time::timeout_at(until, &mut task).await.is_err() {
                task.abort();
                let _ = task.await;
            }
        }
    }

    /// The workspace is deleted, and what waited for it goes too.
    pub(crate) fn forget(&self, workspace: Uuid) {
        self.state()
            .waiting
            .retain(|waiting| waiting.workspace != workspace);
    }

    /// Tries the open workspace's images again, in the order they came.
    pub(crate) fn retry(self: &Arc<Self>) {
        let mut state = self.state();
        let Some((workspace, files)) = state.open.clone() else {
            return;
        };
        let again: Vec<Arc<Waiting>> = state
            .waiting
            .iter()
            .filter(|waiting| waiting.workspace == workspace)
            .cloned()
            .collect();
        if again.is_empty() {
            return;
        }
        let me = self.clone();
        track(
            &mut state.tasks,
            tokio::spawn(async move {
                for waiting in again {
                    if let Err(Unsaved::Refused(_)) = me.save(&files, &waiting).await {
                        tracing::warn!("an image that waited was refused");
                    }
                }
            }),
        );
    }

    /// The open workspace's files, if it is `workspace` and can take one
    /// more image.
    fn room(state: &State, workspace: Uuid) -> Result<RecordFiles, NotAdded> {
        let files = match &state.open {
            Some((open, files)) if *open == workspace => files.clone(),
            _ => return Err(NotAdded::Failed(FileError::Locked.into())),
        };
        if state.waiting.len() >= WAITING_MAX {
            return Err(NotAdded::TooManyWaiting);
        }
        Ok(files)
    }

    /// Saves an image that is safe to store, and keeps it until it is saved
    /// or refused, also when nobody waits for this answer any more.
    pub(crate) async fn add(
        self: &Arc<Self>,
        engine: &ObjectService,
        target: FileTarget,
        image: CleanImage,
        details: FileDetails,
        context: MutationContext,
    ) -> Result<Uuid, NotAdded> {
        let workspace = engine.caller().tenant_id();
        let (answer, answered) = tokio::sync::oneshot::channel();
        let file = {
            let mut state = self.state();
            let files = Self::room(&state, workspace)?;
            let save = engine
                .new_file(&files, target, image, details, context)
                .map_err(|error| match error {
                    Unprepared::Image(ImageRefused) => NotAdded::Image,
                    Unprepared::File(error) => NotAdded::Failed(error.into()),
                    Unprepared::Objects(error) => NotAdded::Refused(error),
                })?;
            let waiting = Arc::new(Waiting {
                workspace,
                file: save.id(),
                save: tokio::sync::Mutex::new(save),
            });
            let file = waiting.file;
            state.waiting.push(waiting.clone());
            let me = self.clone();
            track(
                &mut state.tasks,
                tokio::spawn(async move {
                    let _ = answer.send(me.save(&files, &waiting).await);
                }),
            );
            file
        };
        match answered.await {
            Ok(Ok(saved)) => Ok(saved.id),
            Ok(Err(Unsaved::Refused(error))) => Err(NotAdded::Refused(error)),
            Ok(Err(Unsaved::Kept(error))) => Err(NotAdded::Kept { file, error }),
            // The workspace closed meanwhile.
            Err(_) => Err(NotAdded::Kept {
                file,
                error: FileError::Locked.into(),
            }),
        }
    }

    async fn save(&self, files: &RecordFiles, waiting: &Waiting) -> Result<RecordFile, Unsaved> {
        // Before too, for a save cut short as it commits.
        self.changed.store(true, Ordering::SeqCst);
        let saved = waiting.save.lock().await.save(files).await;
        self.changed.store(true, Ordering::SeqCst);
        match &saved {
            Err(Unsaved::Kept(error)) => {
                tracing::warn!(%error, "an image waits to be saved");
            }
            Ok(_) | Err(Unsaved::Refused(_)) => {
                self.state()
                    .waiting
                    .retain(|other| other.file != waiting.file);
            }
        }
        saved
    }
}

fn track(tasks: &mut Vec<JoinHandle<()>>, task: JoinHandle<()>) {
    tasks.retain(|task| !task.is_finished());
    tasks.push(task);
}

/// The open local workspace's files, as its routes use them.
pub(crate) struct WorkspaceFiles {
    pub saves: Arc<FileSaves>,
    pub files: RecordFiles,
}

#[async_trait]
impl FileKeeper for WorkspaceFiles {
    async fn read(&self, file: Uuid, variant: FileVariant) -> Result<Vec<u8>, RecordFileError> {
        self.files.read(file, variant).await
    }

    async fn add_signature(
        &self,
        engine: &ObjectService,
        target: FileTarget,
        upload: SignatureUpload,
        context: MutationContext,
    ) -> Result<Uuid, NotAdded> {
        // Never what came, only what was made of it.
        let Some(images) = self.saves.signatures.get().cloned() else {
            return Err(NotAdded::Unavailable);
        };
        FileSaves::room(&self.saves.state(), engine.caller().tenant_id())?;
        let clean = tokio::task::spawn_blocking(move || images.clean(&upload.image))
            .await
            .map_err(|_| NotAdded::Image)?
            .map_err(|ImageRefused| NotAdded::Image)?;
        self.saves
            .add(
                engine,
                target,
                clean,
                FileDetails::Signature {
                    signer: upload.signer,
                    replaces: upload.replaces,
                },
                context,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_objects::record_files::Markers;
    use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
    use platform_objects::{
        ObjectCaller, ObjectStore, PhotoSource, OBJECTS_MANAGE_PERMISSION,
        RECORDS_MODIFY_ALL_PERMISSION, RECORDS_VIEW_ALL_PERMISSION,
    };
    use platform_storage::sqlite::SqliteTenantDatabases;
    use serde_json::json;

    const NOTE: &str = "custom:note";
    const PICTURES: &str = "custom:pictures";

    struct Device {
        _directory: tempfile::TempDir,
        databases: Arc<SqliteTenantDatabases>,
        files: RecordFiles,
        engine: ObjectService,
        saves: Arc<FileSaves>,
        workspace: Uuid,
        note: String,
    }

    fn context() -> MutationContext {
        MutationContext::new(Uuid::now_v7())
    }

    impl Device {
        async fn new() -> Self {
            let directory = tempfile::tempdir().expect("dir");
            let databases = Arc::new(SqliteTenantDatabases::new(
                directory.path(),
                SQLITE_MIGRATIONS,
            ));
            let workspace = Uuid::now_v7();
            let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
            let permissions = [
                OBJECTS_MANAGE_PERMISSION,
                RECORDS_VIEW_ALL_PERMISSION,
                RECORDS_MODIFY_ALL_PERMISSION,
            ];
            let engine = ObjectService::new(
                store.clone(),
                ObjectCaller::new(
                    workspace,
                    Uuid::now_v7(),
                    permissions.iter().map(|one| (*one).to_owned()).collect(),
                    Vec::new(),
                ),
            )
            .with_file_fields();
            let from = |value| serde_json::from_value(value).expect("object");
            engine
                .create_object(
                    from(json!({"name": "note", "label": "Note", "plural_label": "Notes"})),
                    context(),
                )
                .await
                .expect("object");
            let field = json!({"name": "pictures", "label": "Pictures", "field_type": "photos"});
            engine
                .create_field(
                    NOTE,
                    serde_json::from_value(field).expect("field"),
                    context(),
                )
                .await
                .expect("field");
            let name = json!({"name": "A"}).as_object().expect("object").clone();
            let note = engine
                .create_record(NOTE, &name, context())
                .await
                .expect("record")
                .public_id;
            let files = RecordFiles::new(store, Arc::new(databases.files().clone()), workspace);
            let saves = Arc::new(FileSaves::new(Arc::default()));
            saves.open(workspace, files.clone());
            Self {
                _directory: directory,
                databases,
                files,
                engine,
                saves,
                workspace,
                note,
            }
        }

        async fn target(&self) -> FileTarget {
            self.engine
                .file_target(NOTE, &self.note, PICTURES)
                .await
                .expect("target")
        }

        /// A photo, as the app itself will add one.
        async fn add(&self, target: FileTarget, content: &str) -> Result<Uuid, NotAdded> {
            let jpeg = [&[0xFF, 0xD8, 0xFF][..], content.as_bytes()].concat();
            let details = FileDetails::Photo {
                source: PhotoSource::Camera,
                caption: None,
            };
            let image = CleanImage::photo(jpeg.clone(), jpeg, (4, 3)).expect("photo");
            self.saves
                .add(&self.engine, target, image, details, context())
                .await
        }

        async fn held(&self) -> Vec<Uuid> {
            let note = self
                .engine
                .get_record(NOTE, &self.note, false)
                .await
                .expect("record");
            note.values
                .get(PICTURES)
                .and_then(|photos| photos.as_array())
                .into_iter()
                .flatten()
                .filter_map(|photo| Uuid::parse_str(photo["id"].as_str()?).ok())
                .collect()
        }

        /// Waits until nothing waits.
        async fn settled(&self) {
            for _ in 0..500 {
                if self.saves.state().waiting.is_empty() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("an image still waits");
        }
    }

    /// A lock through which an image was accepted: it is kept, no sweep
    /// takes it, and it is saved once after the unlock.
    #[tokio::test]
    async fn an_image_the_lock_stopped_is_kept_and_saved_after_it() {
        let device = Device::new().await;
        let (one, two) = (device.target().await, device.target().await);
        device.databases.suspend().await;
        let mut kept = Vec::new();
        for (target, content) in [(one, "one"), (two, "two")] {
            let Err(NotAdded::Kept { file, .. }) = device.add(target, content).await else {
                panic!("kept");
            };
            kept.push(file);
        }
        device.databases.resume().await;
        device.files.sweep(Markers::Keep).await.expect("sweep");
        assert!(device.held().await.is_empty());
        device.saves.retry();
        device.saves.retry();
        device.settled().await;
        assert_eq!(
            device.held().await,
            kept,
            "each once, in the order they came"
        );
        assert!(device.saves.changed.load(Ordering::SeqCst));
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// The page went away as the image was being saved.
    #[tokio::test]
    async fn a_request_that_ends_early_loses_no_image() {
        let device = Device::new().await;
        for content in ["one", "two", "three"] {
            let target = device.target().await;
            let add = device.add(target, content);
            // Polled once, so that it began, and dropped.
            tokio::select! {
                biased;
                _ = add => panic!("saved at once"),
                () = std::future::ready(()) => {}
            }
        }
        device.settled().await;
        assert_eq!(device.held().await.len(), 3);
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// Closing leaves no save running, keeps what is not saved, and takes
    /// no more; another workspace's opening does not touch it.
    #[tokio::test]
    async fn an_image_waits_for_its_own_workspace() {
        let device = Device::new().await;
        let (one, two) = (device.target().await, device.target().await);
        device.databases.suspend().await;
        assert!(matches!(
            device.add(one, "one").await,
            Err(NotAdded::Kept { .. })
        ));
        device.databases.resume().await;
        device.saves.close().await;
        assert!(matches!(
            device.add(two, "two").await,
            Err(NotAdded::Failed(_))
        ));
        device.saves.retry();
        device.saves.open(Uuid::now_v7(), device.files.clone());
        device.saves.close().await;
        assert!(device.held().await.is_empty());
        device.saves.open(device.workspace, device.files.clone());
        device.settled().await;
        assert_eq!(device.held().await.len(), 1);

        // Deleted, it takes what waited with it.
        let target = device.target().await;
        device.databases.suspend().await;
        let _ = device.add(target, "three").await;
        device.saves.forget(device.workspace);
        device.databases.resume().await;
        device.saves.retry();
        device.saves.close().await;
        assert_eq!(device.held().await.len(), 1);
        device.databases.close_all().await;
    }

    #[tokio::test]
    async fn only_so_many_images_wait() {
        let device = Device::new().await;
        let target = device.target().await;
        device.databases.suspend().await;
        for _ in 0..WAITING_MAX {
            assert!(matches!(
                device.add(target.clone(), "one").await,
                Err(NotAdded::Kept { .. })
            ));
        }
        assert!(matches!(
            device.add(target, "more").await,
            Err(NotAdded::TooManyWaiting)
        ));
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// Saves go on while the sweep runs, and it takes none of them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_sweep_takes_no_image_being_saved() {
        let device = Device::new().await;
        let files = device.files.clone();
        let sweeping = tokio::spawn(async move {
            loop {
                files.sweep(Markers::Keep).await.expect("sweep");
                tokio::task::yield_now().await;
            }
        });
        for content in 0..20 {
            let target = device.target().await;
            device
                .add(target, &content.to_string())
                .await
                .expect("saved");
        }
        sweeping.abort();
        let _ = sweeping.await;
        let held = device.held().await;
        assert_eq!(held.len(), 20);
        for file in held {
            for variant in [FileVariant::Original, FileVariant::Preview] {
                device.files.read(file, variant).await.expect("still there");
            }
        }
        device.saves.close().await;
        device.databases.close_all().await;
    }
}
