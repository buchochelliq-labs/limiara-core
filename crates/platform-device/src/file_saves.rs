//! The images on their way to the open local workspace's records (ADR 0055
//! §4).
//!
//! An image can be the only copy there is, so it belongs to the app and not
//! to the request that brought it: from the moment it is accepted it is kept
//! here, with the sweep's note, until its save is over. A page that goes
//! away, a phone that locks or a workspace that closes ends the request and
//! never the image, also while a signature's image is still being made
//! again. What could not be saved is tried again as the workspace opens, at
//! each unlock and about once an hour.
//!
//! What makes an image again can hang, and a thread that hangs cannot be
//! stopped. So each try waits only so long, an image has one such thread at
//! most, and all of them together only a few: the others go on without it.
//!
//! Everything is saved through the open workspace's own files. Another
//! handle on the same folder keeps notes of its own, which the sweep would
//! not see.
//!
//! An image that waits is only in memory, or on disk under a key that is
//! only in memory: it is lost if the app ends first, as ADR 0055 §7 accepts.
//!
//! That one was refused is kept in its workspace until the member hides the
//! notice. While the workspace is closed or locked it waits here, and is
//! written when it can be; if the app ends first, nobody is told.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_objects::file_fields::{Unprepared, SIGNATURE_BYTES_MAX};
use platform_objects::record_files::{
    FileError, FileVariant, RecordFileError, RecordFiles, RefusedImage, Unsaved, REFUSED_FILES_MAX,
};
use platform_objects::{
    AcceptedFile, CleanImage, FieldType, FileDetails, FileSave, FileTarget, ImageRefused,
    MutationContext, ObjectError, ObjectService,
};
use platform_objects_http::{not_added, FileKeeper, NotAdded, SignatureUpload};
use serde::Serialize;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::{timeout_at, Instant};
use uuid::Uuid;

/// The most images of one workspace that wait at a time, those being made
/// again and saved included.
const WAITING_MAX: usize = 20;
/// The most of all workspaces, so that images left waiting in others neither
/// fill the memory nor take this one's whole room at once.
const WAITING_TOTAL_MAX: usize = 2 * WAITING_MAX;

/// More than a refusal's problem ever takes.
const REFUSAL_BYTES_MAX: usize = 64 * 1024;

/// How long a workspace that closes waits for the saves under way. One cut
/// short keeps its image.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// How long making one image again may take. It takes a moment, so what takes
/// longer hangs, and the others do not wait for it.
const CLEAN_WAIT: Duration = Duration::from_secs(5);

/// The most threads that make images again at a time. One is enough, but one
/// that hangs cannot be stopped, so there are a few more, and no more.
const CLEANERS_MAX: usize = 3;

/// Decodes a signature's image and makes it again (ADR 0055 §6). What it is
/// given is untrusted.
pub trait SignatureImages: Send + Sync {
    fn clean(&self, image: &[u8]) -> Result<CleanImage, ImageRefused>;
}

/// An image on its way, as its member may be told of it: where it goes and
/// since when, never the image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileOnItsWay {
    pub file: Uuid,
    pub object: String,
    pub record: String,
    pub field: String,
    /// `photo` or `signature`.
    pub kind: &'static str,
    /// When it was taken, or signed.
    pub at: DateTime<Utc>,
}

/// One that was refused when nobody waited for the answer, or perhaps
/// nobody: a photo's asker says that it heard. Its image is gone, so the
/// member is told until they say they saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefusedFile {
    #[serde(flatten)]
    pub file: FileOnItsWay,
    /// The refusal's most telling code.
    pub code: String,
}

/// The one word the page and the routes have for a file of this field.
pub(crate) fn kind_of(field: FieldType) -> &'static str {
    match field {
        FieldType::Signature => "signature",
        _ => "photo",
    }
}

/// The most telling code of a problem: the engine's own for a value, else
/// the problem's.
pub(crate) fn telling_code(problem: &Value) -> &str {
    problem["errors"][0]["code"]
        .as_str()
        .or_else(|| problem["code"].as_str())
        .unwrap_or_default()
}

/// The open workspace's images that are not in their records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FilesOnTheirWay {
    pub waiting: Vec<FileOnItsWay>,
    pub refused: Vec<RefusedFile>,
}

struct Waiting {
    workspace: Uuid,
    file: Uuid,
    target: FileTarget,
    on_its_way: FileOnItsWay,
    /// Locked through each try, so two never run at once.
    step: tokio::sync::Mutex<Step>,
}

/// How far an image is.
enum Step {
    /// As it came, still to be made again. Untrusted.
    Received(Box<Received>),
    Ready(Box<FileSave>),
}

struct Received {
    accepted: AcceptedFile,
    images: Arc<dyn SignatureImages>,
    /// At most [`SIGNATURE_BYTES_MAX`] bytes.
    image: Arc<Vec<u8>>,
    /// The thread that makes it again, once there is one. A try cut short
    /// leaves it here, and the next one takes what it made.
    making: Option<Making>,
}

struct Making {
    /// No try waits for it after this.
    until: Instant,
    made: JoinHandle<Result<CleanImage, ImageRefused>>,
}

#[derive(Default)]
struct State {
    /// The open workspace and its files.
    open: Option<(Uuid, RecordFiles)>,
    /// In the order they came, those of a closed workspace too.
    waiting: Vec<Arc<Waiting>>,
    /// Refused with nobody waiting for the answer, by workspace, until its
    /// database has them.
    refused: Vec<(Uuid, RefusedImage)>,
    tasks: Vec<JoinHandle<()>>,
    /// The retry under way.
    retrying: Option<AbortHandle>,
    /// Another was asked for since it began, so it goes round once more.
    again: bool,
}

/// The app's one keeper of images on their way.
pub(crate) struct FileSaves {
    state: Mutex<State>,
    signatures: OnceLock<Arc<dyn SignatureImages>>,
    /// Held while a try waits for an image to be made again: one at a time,
    /// for the memory a decoded one takes.
    cleaning: tokio::sync::Mutex<()>,
    /// One for each thread that makes one, until it ends.
    cleaners: Arc<Semaphore>,
    clean_wait: Duration,
    /// Held while refusals are written or one is forgotten, so that none
    /// is written after it was seen.
    refusals: tokio::sync::Mutex<()>,
    /// The workspace changed since its last automatic backup.
    changed: Arc<AtomicBool>,
}

impl FileSaves {
    pub(crate) fn new(changed: Arc<AtomicBool>) -> Self {
        Self {
            state: Mutex::default(),
            signatures: OnceLock::new(),
            cleaning: tokio::sync::Mutex::default(),
            cleaners: Arc::new(Semaphore::new(CLEANERS_MAX)),
            clean_wait: CLEAN_WAIT,
            refusals: tokio::sync::Mutex::default(),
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
        let (open, tasks) = {
            let mut state = self.state();
            let open = state.open.take();
            state.retrying = None;
            state.again = false;
            (open, std::mem::take(&mut state.tasks))
        };
        let until = tokio::time::Instant::now() + CLOSE_WAIT;
        for mut task in tasks {
            if tokio::time::timeout_at(until, &mut task).await.is_err() {
                task.abort();
                let _ = task.await;
            }
        }
        // What is not written now is when it opens again.
        if let Some((workspace, files)) = open {
            let writing = self.write_refused(workspace, &files);
            let _ = tokio::time::timeout(CLOSE_WAIT, writing).await;
        }
    }

    /// The workspace is deleted, and what waited for it goes too.
    pub(crate) fn forget(&self, workspace: Uuid) {
        let mut state = self.state();
        state
            .waiting
            .retain(|waiting| waiting.workspace != workspace);
        state.refused.retain(|(refused, _)| *refused != workspace);
    }

    /// The open workspace's images that wait.
    pub(crate) fn waiting(&self) -> Vec<FileOnItsWay> {
        let state = self.state();
        let Some((open, _)) = &state.open else {
            return Vec::new();
        };
        let waiting = state.waiting.iter().filter(|one| one.workspace == *open);
        waiting.map(|one| one.on_its_way.clone()).collect()
    }

    /// The workspace's refusals that its database does not have yet.
    fn unwritten(&self, workspace: Uuid) -> Vec<RefusedImage> {
        let state = self.state();
        let refused = state.refused.iter().filter(|(of, _)| *of == workspace);
        refused.map(|(_, one)| one.clone()).collect()
    }

    /// The images refused, as far as the caller may be told of them.
    pub(crate) async fn refused(
        &self,
        engine: &ObjectService,
    ) -> Result<Vec<RefusedFile>, ObjectError> {
        let unwritten = self.unwritten(engine.caller().tenant_id());
        let refused = engine.refused_files(&unwritten).await?;
        Ok(refused
            .into_iter()
            .map(|one| RefusedFile {
                file: FileOnItsWay {
                    file: one.id,
                    object: one.object,
                    record: one.record,
                    field: one.field,
                    kind: kind_of(one.kind),
                    at: one.at,
                },
                code: one.code,
            })
            .collect())
    }

    /// The member saw that this image was refused.
    pub(crate) async fn refusal_seen(
        &self,
        engine: &ObjectService,
        file: Uuid,
    ) -> Result<(), ObjectError> {
        let _turn = self.refusals.lock().await;
        let workspace = engine.caller().tenant_id();
        let unwritten = self.unwritten(workspace);
        if engine.refused_file_seen(file, &unwritten).await? {
            self.written(workspace, file);
        }
        Ok(())
    }

    fn written(&self, workspace: Uuid, file: Uuid) {
        self.state()
            .refused
            .retain(|(of, one)| *of != workspace || one.id != file);
    }

    /// Keeps a refusal that nobody waited for. Anything else is no refusal:
    /// the image is saved, or waits.
    async fn note_refusal(self: &Arc<Self>, waiting: &Waiting, error: NotAdded) {
        if matches!(error, NotAdded::Kept { .. }) {
            return;
        }
        tracing::warn!("an image that waited was refused");
        let body = axum::body::to_bytes(not_added(error).into_body(), REFUSAL_BYTES_MAX).await;
        let body: Value = body
            .ok()
            .and_then(|body| serde_json::from_slice(&body).ok())
            .unwrap_or_default();
        let refused =
            waiting
                .target
                .refused(waiting.file, waiting.on_its_way.at, telling_code(&body));
        self.tell(waiting.workspace, refused);
    }

    /// Keeps a refusal of the workspace, open or not, until it is seen.
    pub(crate) fn tell(self: &Arc<Self>, workspace: Uuid, refused: RefusedImage) {
        let mut state = self.state();
        state.refused.push((workspace, refused));
        let over = state.refused.len().saturating_sub(REFUSED_FILES_MAX);
        state.refused.drain(..over);
        self.start_writing(&mut state);
    }

    /// Writes the open workspace's refusals, if there are any.
    fn start_writing(self: &Arc<Self>, state: &mut State) {
        let Some((workspace, files)) = state.open.clone() else {
            return;
        };
        if state.refused.iter().any(|(of, _)| *of == workspace) {
            let me = self.clone();
            let task = tokio::spawn(async move { me.write_refused(workspace, &files).await });
            track(&mut state.tasks, task);
        }
    }

    async fn write_refused(&self, workspace: Uuid, files: &RecordFiles) {
        let _turn = self.refusals.lock().await;
        for refused in self.unwritten(workspace) {
            if let Err(error) = files.keep_refusal(&refused).await {
                tracing::warn!(%error, "a refused image is noted later");
                return;
            }
            self.written(workspace, refused.id);
        }
    }

    /// Tries the open workspace's images again, in the order they came. While
    /// that runs, asking once more makes it go round once more: an image it
    /// passed by before an unlock is tried again after it.
    pub(crate) fn retry(self: &Arc<Self>) {
        let mut state = self.state();
        self.start_writing(&mut state);
        let Some((workspace, _)) = &state.open else {
            return;
        };
        if !state.waiting.iter().any(|one| one.workspace == *workspace) {
            return;
        }
        if state
            .retrying
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            state.again = true;
            return;
        }
        let me = self.clone();
        let task = tokio::spawn(async move { me.retry_all().await });
        state.retrying = Some(task.abort_handle());
        track(&mut state.tasks, task);
    }

    async fn retry_all(self: &Arc<Self>) {
        loop {
            let (files, again) = {
                let mut state = self.state();
                state.again = false;
                let Some((workspace, files)) = state.open.clone() else {
                    return;
                };
                let mut again = state.waiting.clone();
                again.retain(|waiting| waiting.workspace == workspace);
                (files, again)
            };
            // One that is being tried already holds up none of the others.
            let mut busy = Vec::new();
            for waiting in &again {
                match waiting.step.try_lock() {
                    Ok(mut step) => self.try_again(&files, waiting, &mut step).await,
                    Err(_) => busy.push(waiting),
                }
            }
            for waiting in busy {
                let mut step = waiting.step.lock().await;
                self.try_again(&files, waiting, &mut step).await;
            }
            let mut state = self.state();
            if !state.again {
                state.retrying = None;
                return;
            }
        }
    }

    async fn try_again(self: &Arc<Self>, files: &RecordFiles, waiting: &Waiting, step: &mut Step) {
        // Saved, refused or forgotten since the list was made.
        let waits = self
            .state()
            .waiting
            .iter()
            .any(|one| one.file == waiting.file);
        if !waits {
            return;
        }
        if let Err(error) = self.save(files, waiting, step).await {
            self.note_refusal(waiting, error).await;
        }
    }

    /// The open workspace's files, if it is `workspace` and can take one
    /// more image.
    fn room(state: &State, workspace: Uuid) -> Result<RecordFiles, NotAdded> {
        let files = match &state.open {
            Some((open, files)) if *open == workspace => files.clone(),
            _ => return Err(NotAdded::Failed(FileError::Locked.into())),
        };
        if Self::free(state, workspace) == 0 {
            return Err(NotAdded::TooManyWaiting);
        }
        Ok(files)
    }

    /// How many more of the workspace's images may wait now.
    fn free(state: &State, workspace: Uuid) -> usize {
        let mine = |waiting: &&Arc<Waiting>| waiting.workspace == workspace;
        WAITING_MAX
            .saturating_sub(state.waiting.iter().filter(mine).count())
            .min(WAITING_TOTAL_MAX.saturating_sub(state.waiting.len()))
    }

    /// The same, to be asked before an image is taken.
    pub(crate) fn places(&self, workspace: Uuid) -> usize {
        Self::free(&self.state(), workspace)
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
        let place = target.clone();
        self.keep(engine.caller().tenant_id(), &place, |files| {
            let accepted = engine.accept_file(target, details, context)?;
            let at = accepted.at();
            let save = accepted.with_image(files, image)?;
            Ok((save.id(), at, Step::Ready(Box::new(save))))
        })
        .await
    }

    /// Makes a signature's image again and saves it, as [`Self::add`].
    pub(crate) async fn add_signature(
        self: &Arc<Self>,
        engine: &ObjectService,
        target: FileTarget,
        upload: SignatureUpload,
        context: MutationContext,
    ) -> Result<Uuid, NotAdded> {
        let Some(images) = self.signatures.get().cloned() else {
            return Err(NotAdded::Unavailable);
        };
        if upload.image.len() > SIGNATURE_BYTES_MAX {
            return Err(NotAdded::Image);
        }
        let place = target.clone();
        self.keep(engine.caller().tenant_id(), &place, |_| {
            let details = FileDetails::Signature {
                signer: upload.signer,
                replaces: upload.replaces,
            };
            let accepted = engine.accept_file(target, details, context)?;
            Ok((
                accepted.id(),
                accepted.at(),
                Step::Received(Box::new(Received {
                    accepted,
                    images,
                    image: Arc::new(upload.image),
                    making: None,
                })),
            ))
        })
        .await
    }

    /// Takes one more image, if there is room, and starts its first try in a
    /// task of its own.
    async fn keep(
        self: &Arc<Self>,
        workspace: Uuid,
        target: &FileTarget,
        accept: impl FnOnce(&RecordFiles) -> Result<(Uuid, DateTime<Utc>, Step), Unprepared>,
    ) -> Result<Uuid, NotAdded> {
        let (answer, answered) = tokio::sync::oneshot::channel();
        let file = {
            let mut state = self.state();
            let files = Self::room(&state, workspace)?;
            let (file, at, step) = accept(&files).map_err(unprepared)?;
            let (object, record, field) = target.place();
            let waiting = Arc::new(Waiting {
                workspace,
                file,
                target: target.clone(),
                on_its_way: FileOnItsWay {
                    file,
                    object: object.to_owned(),
                    record: record.to_owned(),
                    field: field.to_owned(),
                    kind: kind_of(target.kind()),
                    at,
                },
                step: tokio::sync::Mutex::new(step),
            });
            state.waiting.push(waiting.clone());
            let me = self.clone();
            track(
                &mut state.tasks,
                tokio::spawn(async move {
                    let mut step = waiting.step.lock().await;
                    let saved = me.save(&files, &waiting, &mut step).await;
                    // Whoever brought it is gone, and does not hear of it.
                    if let Err(Err(error)) = answer.send(saved) {
                        me.note_refusal(&waiting, error).await;
                    }
                }),
            );
            file
        };
        // No answer: the workspace closed meanwhile.
        answered.await.unwrap_or_else(|_| {
            Err(NotAdded::Kept {
                file,
                error: FileError::Locked.into(),
            })
        })
    }

    /// One try. The image goes on waiting only when this answers
    /// [`NotAdded::Kept`], or never answers.
    async fn save(
        &self,
        files: &RecordFiles,
        waiting: &Waiting,
        step: &mut Step,
    ) -> Result<Uuid, NotAdded> {
        let saved = self.try_save(files, waiting.file, step).await;
        match &saved {
            Err(NotAdded::Kept { error, .. }) => {
                tracing::warn!(%error, "an image waits to be saved");
            }
            _ => self
                .state()
                .waiting
                .retain(|other| other.file != waiting.file),
        }
        saved
    }

    async fn try_save(
        &self,
        files: &RecordFiles,
        file: Uuid,
        step: &mut Step,
    ) -> Result<Uuid, NotAdded> {
        let kept = |error| NotAdded::Kept { file, error };
        if let Step::Received(received) = step {
            let clean = self.clean(received).await.map_err(|unmade| match unmade {
                Unmade::Refused => NotAdded::Image,
                Unmade::NotYet => kept(late().into()),
            })?;
            let save = received.accepted.clone().with_image(files, clean);
            *step = Step::Ready(Box::new(save.map_err(|error| match error {
                Unprepared::File(error) => kept(error.into()),
                error => unprepared(error),
            })?));
        }
        let Step::Ready(save) = step else {
            return Err(kept(late().into()));
        };
        // Before too, for a save cut short as it commits.
        self.changed.store(true, Ordering::SeqCst);
        let saved = save.save(files).await;
        self.changed.store(true, Ordering::SeqCst);
        match saved {
            Ok(saved) => Ok(saved.id),
            Err(Unsaved::Refused(error)) => Err(NotAdded::Refused(error)),
            Err(Unsaved::Kept(error)) => Err(kept(error)),
        }
    }

    /// The image made again, away from the tasks that answer requests.
    async fn clean(&self, received: &mut Received) -> Result<CleanImage, Unmade> {
        let _turn;
        if received.making.is_none() {
            // Long enough for one that hangs to give its turn up.
            _turn = timeout_at(Instant::now() + 2 * self.clean_wait, self.cleaning.lock())
                .await
                .map_err(|_| Unmade::NotYet)?;
            let cleaner = self
                .cleaners
                .clone()
                .try_acquire_owned()
                .map_err(|_| Unmade::NotYet)?;
            let (images, image) = (received.images.clone(), received.image.clone());
            received.making = Some(Making {
                until: Instant::now() + self.clean_wait,
                made: tokio::task::spawn_blocking(move || {
                    // Until it ends, though nobody may wait for it by then.
                    let _cleaner = cleaner;
                    images.clean(&image)
                }),
            });
        }
        let Some(making) = &mut received.making else {
            return Err(Unmade::NotYet);
        };
        // After its time this only takes what is made already.
        let made = timeout_at(making.until, &mut making.made)
            .await
            .map_err(|_| Unmade::NotYet)?;
        received.making = None;
        match made {
            Ok(clean) => clean.map_err(|ImageRefused| Unmade::Refused),
            // It would do so every time.
            Err(error) if error.is_panic() => Err(Unmade::Refused),
            Err(_) => Err(Unmade::NotYet),
        }
    }
}

/// Why there is no image made again.
enum Unmade {
    Refused,
    /// It takes too long, or too many others do.
    NotYet,
}

fn late() -> FileError {
    FileError::Io(std::io::ErrorKind::TimedOut.into())
}

fn unprepared(error: Unprepared) -> NotAdded {
    match error {
        Unprepared::Image(ImageRefused) => NotAdded::Image,
        Unprepared::File(error) => NotAdded::Failed(error.into()),
        Unprepared::Objects(error) => NotAdded::Refused(error),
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
        self.saves
            .add_signature(engine, target, upload, context)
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
    const MARK: &str = "custom:mark";

    /// The shell protects the folder of files; without it an iPhone writes
    /// none.
    struct Protected;

    #[async_trait]
    impl crate::FileProtection for Protected {
        async fn protect(&self, _: &std::path::Path) -> bool {
            true
        }
    }

    /// Makes images again only while its gate is open.
    #[derive(Default)]
    struct Gate {
        open: AtomicBool,
        entered: std::sync::atomic::AtomicUsize,
        /// Lets those that hang come to an end.
        released: AtomicBool,
    }

    impl SignatureImages for Gate {
        fn clean(&self, image: &[u8]) -> Result<CleanImage, ImageRefused> {
            self.entered.fetch_add(1, Ordering::SeqCst);
            // Not for ever: a test that failed must end.
            for _ in 0..4_000 {
                let hangs = image.starts_with(b"hang") && !self.released.load(Ordering::SeqCst);
                if self.open.load(Ordering::SeqCst) && !hangs {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_ne!(image, b"broken", "a decoder that fails");
            CleanImage::signature([&b"\x89PNG\r\n\x1a\n"[..], image].concat(), (4, 3))
        }
    }

    fn upload(image: &[u8]) -> SignatureUpload {
        SignatureUpload {
            image: image.to_vec(),
            signer: "Ana".into(),
            replaces: None,
        }
    }

    struct Device {
        _directory: tempfile::TempDir,
        databases: Arc<SqliteTenantDatabases>,
        files: RecordFiles,
        engine: ObjectService,
        saves: Arc<FileSaves>,
        workspace: Uuid,
        note: String,
        gate: Arc<Gate>,
    }

    fn context() -> MutationContext {
        MutationContext::new(Uuid::now_v7())
    }

    impl Device {
        async fn new() -> Self {
            Self::with_clean_wait(CLEAN_WAIT).await
        }

        async fn with_clean_wait(clean_wait: Duration) -> Self {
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
            for (name, kind) in [("pictures", "photos"), ("mark", "signature")] {
                let field = json!({"name": name, "label": name, "field_type": kind});
                engine
                    .create_field(
                        NOTE,
                        serde_json::from_value(field).expect("field"),
                        context(),
                    )
                    .await
                    .expect("field");
            }
            let name = json!({"name": "A"}).as_object().expect("object").clone();
            let note = engine
                .create_record(NOTE, &name, context())
                .await
                .expect("record")
                .public_id;
            databases.files().set_protection(Arc::new(Protected));
            let files = RecordFiles::new(store, Arc::new(databases.files().clone()), workspace);
            let mut saves = FileSaves::new(Arc::default());
            saves.clean_wait = clean_wait;
            let saves = Arc::new(saves);
            saves.open(workspace, files.clone());
            let gate = Arc::new(Gate::default());
            saves.set_signature_images(gate.clone());
            Self {
                _directory: directory,
                databases,
                files,
                engine,
                saves,
                workspace,
                note,
                gate,
            }
        }

        async fn refused(&self) -> Vec<RefusedFile> {
            self.saves.refused(&self.engine).await.expect("refused")
        }

        async fn seen(&self, file: Uuid) {
            let seen = self.saves.refusal_seen(&self.engine, file).await;
            seen.expect("seen");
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

        /// Sends a signature through the workspace's own route.
        async fn sign(&self, image: &[u8]) -> Result<Uuid, NotAdded> {
            let target = self
                .engine
                .file_target(NOTE, &self.note, MARK)
                .await
                .expect("target");
            WorkspaceFiles {
                saves: self.saves.clone(),
                files: self.files.clone(),
            }
            .add_signature(&self.engine, target, upload(image), context())
            .await
        }

        /// Starts one and answers once its image is being made again.
        async fn signing(self: &Arc<Self>) -> JoinHandle<Result<Uuid, NotAdded>> {
            let device = self.clone();
            let before = self.gate.entered.load(Ordering::SeqCst);
            let signing = tokio::spawn(async move { device.sign(b"one").await });
            while self.gate.entered.load(Ordering::SeqCst) == before {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            signing
        }

        fn open_gate(&self) {
            self.gate.open.store(true, Ordering::SeqCst);
        }

        async fn signed(&self) -> Option<Uuid> {
            let note = self
                .engine
                .get_record(NOTE, &self.note, false)
                .await
                .expect("record");
            Uuid::parse_str(note.values.get(MARK)?["id"].as_str()?).ok()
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

    /// Two signatures wait through a lock, and only one can be the field's:
    /// the member is told of the other, once, until they saw it.
    #[tokio::test]
    async fn a_refusal_nobody_waited_for_is_kept_for_the_member() {
        let device = Device::new().await;
        device.open_gate();
        let target = device.target().await;
        device.databases.suspend().await;
        let _ = device.add(target, "photo").await;
        let waiting = device.saves.waiting();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].kind, "photo");
        assert_eq!(
            (
                waiting[0].object.as_str(),
                waiting[0].record.as_str(),
                waiting[0].field.as_str()
            ),
            (NOTE, device.note.as_str(), PICTURES)
        );
        device.databases.resume().await;
        device.saves.retry();
        device.settled().await;
        assert!(device.saves.waiting().is_empty());
        assert!(device.refused().await.is_empty());

        let mark = device
            .engine
            .file_target(NOTE, &device.note, MARK)
            .await
            .expect("target");
        device.databases.suspend().await;
        let mut kept = Vec::new();
        for _ in 0..2 {
            let answer = device
                .saves
                .add_signature(&device.engine, mark.clone(), upload(b"one"), context())
                .await;
            let Err(NotAdded::Kept { file, .. }) = answer else {
                panic!("kept");
            };
            kept.push(file);
        }
        device.databases.resume().await;
        device.saves.retry();
        device.settled().await;
        assert_eq!(device.signed().await, Some(kept[0]));
        let told = device.refused().await;
        assert!(device.saves.waiting().is_empty());
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].file.file, kept[1]);
        assert_eq!(told[0].file.kind, "signature");
        assert_eq!(told[0].code, "records.signature_changed");

        // Written as the workspace closes, and there when it opens again.
        device.saves.close().await;
        assert!(device.saves.state().refused.is_empty());
        device.saves.open(device.workspace, device.files.clone());
        assert_eq!(device.refused().await, told);
        device.seen(kept[1]).await;
        assert!(device.refused().await.is_empty());
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// Refused while its workspace is closed: it waits in memory, only so
    /// many of them, and goes with the workspace when that is deleted.
    #[tokio::test]
    async fn a_refusal_waits_for_its_workspace_and_is_written_when_it_opens() {
        let device = Device::new().await;
        let target = device.target().await;
        let one = |at: usize| {
            let at = Utc::now() + chrono::TimeDelta::seconds(at as i64);
            target.refused(Uuid::now_v7(), at, "photos.not_fetched")
        };
        device.saves.close().await;
        for at in 0..=REFUSED_FILES_MAX {
            device.saves.tell(device.workspace, one(at));
        }
        assert_eq!(device.saves.unwritten(device.workspace).len(), 100);
        device.saves.open(device.workspace, device.files.clone());
        for _ in 0..500 {
            if device.saves.unwritten(device.workspace).is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(device.saves.unwritten(device.workspace).is_empty());
        assert_eq!(device.refused().await.len(), 100);

        // Seen before it could be written: it is not written after that.
        device.saves.close().await;
        let late = one(500);
        device.saves.tell(device.workspace, late.clone());
        device.seen(late.id).await;
        assert!(device.saves.unwritten(device.workspace).is_empty());
        device.saves.tell(device.workspace, late);
        device.saves.forget(device.workspace);
        assert!(device.saves.unwritten(device.workspace).is_empty());
        device.databases.close_all().await;
    }

    /// Refused while its workspace closes, when no task may start: the close
    /// writes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refusal_made_as_the_workspace_closes_is_written() {
        let device = Arc::new(Device::new().await);
        let before = device.gate.entered.load(Ordering::SeqCst);
        let signing = {
            let device = device.clone();
            tokio::spawn(async move { device.sign(b"broken").await })
        };
        while device.gate.entered.load(Ordering::SeqCst) == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        signing.abort();
        let _ = signing.await;
        let closing = {
            let device = device.clone();
            tokio::spawn(async move { device.saves.close().await })
        };
        while device.saves.state().open.is_some() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        device.open_gate();
        closing.await.expect("closed");
        assert!(device.saves.state().refused.is_empty());
        let told = device.engine.refused_files(&[]).await.expect("refused");
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].code, "files.image_invalid");
        device.databases.close_all().await;
    }

    /// Hidden while it is being written: that ends first, so that it is not
    /// written after it was forgotten.
    #[tokio::test]
    async fn a_refusal_hidden_as_it_is_written_does_not_come_back() {
        let device = Arc::new(Device::new().await);
        let target = device.target().await;
        let one = target.refused(Uuid::now_v7(), Utc::now(), "photos.failed");
        let writing = device.saves.refusals.lock().await;
        device
            .saves
            .state()
            .refused
            .push((device.workspace, one.clone()));
        let hiding = {
            let (device, file) = (device.clone(), one.id);
            tokio::spawn(async move { device.seen(file).await })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        device.files.keep_refusal(&one).await.expect("kept");
        drop(writing);
        hiding.await.expect("hidden");
        assert!(device.refused().await.is_empty());
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// The page went away, and then the image was refused at its first try.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refusal_of_a_request_that_ended_is_kept_for_the_member() {
        let device = Arc::new(Device::new().await);
        let before = device.gate.entered.load(Ordering::SeqCst);
        let signing = {
            let device = device.clone();
            tokio::spawn(async move { device.sign(b"broken").await })
        };
        while device.gate.entered.load(Ordering::SeqCst) == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        signing.abort();
        let _ = signing.await;
        device.open_gate();
        for _ in 0..500 {
            if !device.refused().await.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let refused = device.refused().await;
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].code, "files.image_invalid");
        // One the page was told of is not told twice.
        assert!(matches!(device.sign(b"broken").await, Err(NotAdded::Image)));
        assert_eq!(device.refused().await.len(), 1);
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

    /// The page went away while the image was being made again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_that_ends_while_its_image_is_made_again_loses_nothing() {
        let device = Arc::new(Device::new().await);
        let signing = device.signing().await;
        signing.abort();
        let _ = signing.await;
        device.open_gate();
        device.settled().await;
        assert!(device.signed().await.is_some());
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// The phone locks, or the workspace closes, while an image is being
    /// made again: the page is told it is kept, and it is saved once after.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_lock_or_a_close_while_an_image_is_made_again_keeps_it() {
        let device = Arc::new(Device::new().await);
        let signing = device.signing().await;
        device.databases.suspend().await;
        device.open_gate();
        let Err(NotAdded::Kept { file, .. }) = signing.await.expect("answered") else {
            panic!("kept through a lock");
        };
        device.databases.resume().await;
        device.saves.retry();
        device.settled().await;
        assert_eq!(device.signed().await, Some(file));
        device.saves.close().await;
        device.databases.close_all().await;

        let device = Arc::new(Device::new().await);
        let signing = device.signing().await;
        device.saves.close().await;
        let Err(NotAdded::Kept { file, .. }) = signing.await.expect("answered") else {
            panic!("kept through a close");
        };
        assert_eq!(device.signed().await, None);
        device.open_gate();
        device.saves.open(device.workspace, device.files.clone());
        device.settled().await;
        assert_eq!(device.signed().await, Some(file));
        device.saves.close().await;
        device.databases.close_all().await;
    }

    #[tokio::test]
    async fn an_image_that_is_refused_waits_for_nothing() {
        let device = Device::new().await;
        device.open_gate();
        for image in [&b"broken"[..], &vec![b'a'; SIGNATURE_BYTES_MAX + 1]] {
            assert!(matches!(device.sign(image).await, Err(NotAdded::Image)));
            assert!(device.saves.state().waiting.is_empty());
        }
        device.sign(b"one").await.expect("the next is taken");
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// Images being made again have a place like those that wait, one is
    /// made at a time, and each workspace has its own places, up to a total.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn images_being_made_again_count_and_workspaces_do_not_crowd_each_other() {
        let device = Arc::new(Device::new().await);
        let mut signing = vec![device.signing().await];
        for _ in 1..WAITING_MAX {
            let device = device.clone();
            signing.push(tokio::spawn(async move { device.sign(b"one").await }));
        }
        while device.saves.state().waiting.len() < WAITING_MAX {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(matches!(
            device.sign(b"more").await,
            Err(NotAdded::TooManyWaiting)
        ));
        assert_eq!(device.gate.entered.load(Ordering::SeqCst), 1);
        {
            let mut state = device.saves.state();
            let another = Uuid::now_v7();
            state.open = Some((another, device.files.clone()));
            FileSaves::room(&state, another).expect("another workspace's own places");
            // As many again, of other workspaces.
            let more: Vec<_> = state.waiting.clone();
            state.waiting.extend(more);
            assert!(matches!(
                FileSaves::room(&state, another),
                Err(NotAdded::TooManyWaiting)
            ));
            state.waiting.truncate(WAITING_MAX);
            state.open = Some((device.workspace, device.files.clone()));
        }
        device.open_gate();
        let mut saved = 0;
        for signing in signing {
            saved += usize::from(signing.await.expect("answered").is_ok());
        }
        assert_eq!(saved, 1, "the others were not asked to replace it");
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// The answer, which must come although a cleaner hangs.
    async fn soon<T>(answer: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(3), answer)
            .await
            .expect("an answer in time")
    }

    /// A cleaner that hangs holds up its own image and no other, is not
    /// started again for it, and what it makes in the end is saved.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cleaner_that_hangs_stops_no_other_image() {
        let device = Device::with_clean_wait(Duration::from_millis(200)).await;
        device.open_gate();
        let Err(NotAdded::Kept { file, .. }) = soon(device.sign(b"hang")).await else {
            panic!("kept, and said so");
        };
        // Photos that wait behind it are saved by the retry.
        let target = device.target().await;
        device.databases.suspend().await;
        assert!(matches!(
            soon(device.add(target, "one")).await,
            Err(NotAdded::Kept { .. })
        ));
        device.databases.resume().await;
        for _ in 0..5 {
            device.saves.retry();
        }
        assert!(
            device.saves.state().tasks.len() <= 2,
            "a retry while one runs starts no other"
        );
        soon(async {
            while device.held().await.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        for _ in 0..5 {
            device.saves.retry();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(device.gate.entered.load(Ordering::SeqCst), 1);
        // Another signature is made again meanwhile, also after a close.
        soon(device.saves.close()).await;
        device.saves.open(device.workspace, device.files.clone());
        let one = soon(device.sign(b"one")).await.expect("saved");
        assert_eq!(device.signed().await, Some(one));
        let removed = json!({MARK: null}).as_object().expect("object").clone();
        let version = device
            .engine
            .get_record(NOTE, &device.note, false)
            .await
            .expect("record")
            .version;
        device
            .engine
            .update_record(NOTE, &device.note, version, &removed, context())
            .await
            .expect("removed");
        // It ends after all.
        device.gate.released.store(true, Ordering::SeqCst);
        while device.signed().await.is_none() {
            device.saves.retry();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(device.signed().await, Some(file));
        assert_eq!(device.gate.entered.load(Ordering::SeqCst), 2);
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// A thread that hangs cannot be stopped, so there are only so many.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn time_outs_start_only_so_many_cleaners() {
        let device = Device::with_clean_wait(Duration::from_millis(50)).await;
        device.open_gate();
        for image in [&b"hang"[..], b"hang", b"hang", b"hang", b"one"] {
            assert!(matches!(
                soon(device.sign(image)).await,
                Err(NotAdded::Kept { .. })
            ));
        }
        for _ in 0..5 {
            device.saves.retry();
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        assert_eq!(
            device.gate.entered.load(Ordering::SeqCst),
            CLEANERS_MAX,
            "threads"
        );
        // A photo needs none of them.
        let target = device.target().await;
        soon(device.add(target, "one")).await.expect("saved");
        device.gate.released.store(true, Ordering::SeqCst);
        while !device.saves.state().waiting.is_empty() {
            device.saves.retry();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(device.signed().await.is_some());
        device.saves.close().await;
        device.databases.close_all().await;
    }

    /// The unlock comes while a retry begun before it still runs: what that
    /// one passed by is tried again.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_retry_asked_for_while_one_runs_is_made_after_it() {
        let device = Device::new().await;
        let (one, two) = (device.target().await, device.target().await);
        device.databases.suspend().await;
        for (target, content) in [(one, "one"), (two, "two")] {
            let _ = device.add(target, content).await;
        }
        let busy = device.saves.state().waiting[0].clone();
        let step = busy.step.lock().await;
        device.saves.retry();
        tokio::time::sleep(Duration::from_millis(200)).await;
        device.databases.resume().await;
        device.saves.retry();
        drop(step);
        device.settled().await;
        assert_eq!(device.held().await.len(), 2);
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
