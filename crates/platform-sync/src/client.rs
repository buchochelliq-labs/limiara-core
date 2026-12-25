//! The sync loop (ADR 0024 §3–4, "Continual sync").

use crate::marks::{Marked, StepMarks, SyncStep};
use crate::transport::{StreamEvent, SyncTransport};
use crate::wire::{problem_code, remote_object, remote_record};
use crate::SyncError;
use futures_util::StreamExt;
use platform_objects::{
    Applied, Choices, DefinitionsApplied, Merge, MutationContext, ObjectError, ObjectService,
    PushAnswer, PushBatch, PushReport, Record, RemoteRecord, StepFetch,
};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// Changes read per page.
const PAGE: u16 = 200;
/// Record ids per revocation request (`sync.manifest_too_large` above).
const MANIFEST_MAX: usize = 1_000;
/// Composite requests one sync sends at most, so a queue that keeps
/// growing while it drains cannot hold the loop.
const PUSH_ROUNDS_MAX: usize = 40;
const VERSION_CONFLICT: &str = "records.version_conflict";
/// How long the foreground loop waits after a local change before it
/// pushes, so a burst of edits goes as one composite request.
const PUSH_PAUSE: Duration = Duration::from_millis(750);
/// How often the foreground loop confirms contact with the server while
/// the stream stays open, so a connected device's offline lease never runs
/// out (ADR 0024 §4).
const RENEW_EVERY: Duration = Duration::from_secs(5 * 60);
/// How often a sync asks for the member's device pins when nothing else
/// calls for it (ADR 0041 §8). A pin's window moves with the day and the
/// change log brings most of what it keeps, so fifteen minutes keeps a
/// device current without a query per sync; new definitions and a
/// reconnect ask at once.
const PINS_EVERY: Duration = Duration::from_secs(15 * 60);

/// A record the member and the server both changed in ways that need the
/// member's choice. The app shows `merge` and calls [`SyncClient::settle`].
#[derive(Debug, Clone, PartialEq)]
pub struct PendingConflict {
    pub object: String,
    pub public_id: String,
    pub merge: Merge,
}

/// What one sync did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncReport {
    /// The definitions taken, when the server's had moved.
    pub definitions: Option<DefinitionsApplied>,
    /// Records forgotten because the member can no longer read them.
    pub revoked: usize,
    /// Each composite request's outcome.
    pub pushed: Vec<PushReport>,
    /// Server records stored by the pull.
    pub pulled: usize,
    /// Whether the pull read every record again: on the first sync, and
    /// when the stored position had expired.
    pub resynced: bool,
    /// Records whose server copy merged with the member's edits on its own,
    /// as `(object, public id)`; the merged edits push against the server's
    /// version.
    pub merged: Vec<(String, String)>,
    /// Records waiting for the member's choice.
    pub conflicts: Vec<PendingConflict>,
    /// The members and roles taken into the offline directory, as
    /// `(members, roles)`.
    pub directory: Option<(usize, usize)>,
    /// The version of the workspace settings taken, when they changed.
    pub workspace_settings: Option<i64>,
    /// The member's drafts on the device that expired (ADR 0036 §9).
    pub drafts_expired: i64,
    /// Records the member's device pins keep that the replica did not hold,
    /// fetched in full by this sync (ADR 0041 §8).
    pub pinned: usize,
    /// Whether this sync asked for the device pins: after new definitions,
    /// a reconnect, or once [`SyncClient::with_pins_every`] has passed.
    pub pins_checked: bool,
    /// The error code that stopped this sync's device pins, which never
    /// stops the sync: the next one asks again.
    pub pins_failed: Option<String>,
}

/// Where the app hands the sync loop the replica's engine for the member
/// as they are now, after it reread their profile and their permissions or
/// roles had changed. The loop takes it up between steps: a step in flight
/// finishes as the member it started as. The last engine handed over wins.
#[derive(Clone, Default)]
pub struct EngineHandoff(Arc<Handoff>);

#[derive(Default)]
struct Handoff {
    next: std::sync::Mutex<Option<ObjectService>>,
    handed: Notify,
}

impl EngineHandoff {
    /// `engine` is the replica's engine as [`SyncClient::new`] takes it,
    /// over the same replica, with the member's current permissions and
    /// roles.
    pub fn set(&self, engine: ObjectService) {
        *self
            .0
            .next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(engine);
        self.0.handed.notify_one();
    }

    fn take(&self) -> Option<ObjectService> {
        self.0
            .next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    fn waiting(&self) -> bool {
        self.0
            .next
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }
}

/// Rereads who the member is when the server says their access changed
/// ([`SyncClient::with_member_refresh`]).
#[async_trait::async_trait]
pub trait MemberRefresh: Send + Sync {
    /// Rereads the member's profile from the server and, when their
    /// permissions or roles differ from the engine the loop holds, hands
    /// the loop an engine for them through [`SyncClient::handoff`] before
    /// it returns. The loop then takes the definitions as that member. An
    /// error stops the sync, which the app retries: definitions are not
    /// taken, and nothing more is pushed, as a member the server no longer
    /// describes.
    async fn refresh(&self) -> Result<(), SyncError>;
}

/// Holds the step lock, and takes up an engine the app handed over when
/// the step begins and when it ends, never in between.
struct Step<'a, T: SyncTransport> {
    client: &'a SyncClient<T>,
    _held: tokio::sync::MutexGuard<'a, ()>,
}

impl<T: SyncTransport> Drop for Step<'_, T> {
    fn drop(&mut self) {
        self.client.adopt();
    }
}

/// Clears a background sync's deadline when dropped.
struct ClearDeadline<'a, T: SyncTransport>(&'a SyncClient<T>);

impl<T: SyncTransport> Drop for ClearDeadline<'_, T> {
    fn drop(&mut self) {
        self.0.set_deadline(None);
    }
}

/// Drives one replica's sync with its server workspace.
pub struct SyncClient<T: SyncTransport> {
    /// The replica's engine, acting as the member. It is replaced only
    /// between steps, or by the step that asked who the member now is.
    engine: std::sync::RwLock<Arc<ObjectService>>,
    /// Where the app hands over an engine for a member whose permissions
    /// or roles changed ([`SyncClient::handoff`]).
    handoff: EngineHandoff,
    /// Asked who the member is when the server's access version moved.
    members: Option<Arc<dyn MemberRefresh>>,
    transport: T,
    /// Whether the next sync asks for the revocation set: after start and
    /// after each reconnect.
    revoke: AtomicBool,
    /// The server's purge count when this client last looked (ADR 0035
    /// G2). A purge leaves no change in the log, so when the count moves
    /// the next sync asks for the revocation set, which names the purged
    /// records the replica still holds.
    purges: std::sync::Mutex<Option<i64>>,
    /// Signalled by [`SyncClient::local_change`].
    changed: Notify,
    push_pause: Duration,
    renew_every: Duration,
    /// When a background sync must stop ([`SyncClient::wake`]).
    deadline: std::sync::Mutex<Option<tokio::time::Instant>>,
    /// Held by each step that talks to the server or writes the replica, so
    /// a background wake and the foreground loop never interleave: neither
    /// pushes the same queued change twice, and the wake's deadline cuts off
    /// only the wake's own requests.
    step: tokio::sync::Mutex<()>,
    /// Told when each step starts and ends ([`SyncClient::with_marks`]).
    marks: Option<Arc<dyn StepMarks>>,
    /// When the device pins were last taken in full, by the wall clock, so
    /// a sync asks for them only now and then (`PINS_EVERY`).
    pins_at: std::sync::Mutex<Option<std::time::SystemTime>>,
    pins_every: Duration,
    /// The wall clock ([`SyncClient::with_wall_clock`]).
    wall_clock: WallClock,
}

/// Reads the wall clock.
pub type WallClock = Arc<dyn Fn() -> std::time::SystemTime + Send + Sync>;

impl<T: SyncTransport> SyncClient<T> {
    /// `engine` is the device's replica engine (`with_replica`, and
    /// `with_client_ids` so offline records keep their ids).
    pub fn new(engine: ObjectService, transport: T) -> Self {
        Self {
            engine: std::sync::RwLock::new(Arc::new(engine)),
            handoff: EngineHandoff::default(),
            members: None,
            transport,
            revoke: AtomicBool::new(true),
            purges: std::sync::Mutex::new(None),
            changed: Notify::new(),
            push_pause: PUSH_PAUSE,
            renew_every: RENEW_EVERY,
            deadline: std::sync::Mutex::new(None),
            step: tokio::sync::Mutex::new(()),
            marks: None,
            pins_at: std::sync::Mutex::new(None),
            pins_every: PINS_EVERY,
            wall_clock: Arc::new(std::time::SystemTime::now),
        }
    }

    /// How often a sync asks for the device pins when neither new
    /// definitions nor a reconnect call for it; fifteen minutes by default.
    pub fn with_pins_every(mut self, every: Duration) -> Self {
        self.pins_every = every;
        self
    }

    /// Where the client reads the wall clock; the system's by default.
    /// The pins' interval counts by it, not by a monotonic clock, which
    /// stops while a phone sleeps.
    pub fn with_wall_clock(mut self, clock: WallClock) -> Self {
        self.wall_clock = clock;
        self
    }

    /// Marks each step while it runs, for the device's battery reports.
    pub fn with_marks(mut self, marks: Arc<dyn StepMarks>) -> Self {
        self.marks = Some(marks);
        self
    }

    fn mark(&self, step: SyncStep) -> Marked {
        Marked::begin(self.marks.as_ref(), step)
    }

    /// How long [`SyncClient::follow`] waits after a local change before it
    /// pushes.
    /// How often [`SyncClient::follow`] confirms contact with the server
    /// while the stream stays open. Keep it well under the workspace's
    /// offline limit.
    pub fn with_renew_every(mut self, every: Duration) -> Self {
        self.renew_every = every;
        self
    }

    pub fn with_push_pause(mut self, pause: Duration) -> Self {
        self.push_pause = pause;
        self
    }

    /// The app calls this after each local write, so the foreground loop
    /// pushes it after a short pause.
    pub fn local_change(&self) {
        self.changed.notify_one();
    }

    /// The replica's engine as the loop holds it now.
    pub fn engine(&self) -> Arc<ObjectService> {
        self.engine
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Where the app hands the loop an engine for the member as they are
    /// now. The loop takes it up between steps, then takes the definitions
    /// again as that member, since the object access they grant is granted
    /// to the member's roles.
    pub fn handoff(&self) -> EngineHandoff {
        self.handoff.clone()
    }

    /// Asks `members` who the member is whenever the server's access
    /// version differs from the one the definitions were taken under,
    /// before taking them again.
    pub fn with_member_refresh(mut self, members: Arc<dyn MemberRefresh>) -> Self {
        self.members = Some(members);
        self
    }

    /// Takes up the engine the app handed over, if any.
    fn adopt(&self) {
        if let Some(engine) = self.handoff.take() {
            *self
                .engine
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(engine);
        }
    }

    /// Waits for the step in flight, then begins one.
    async fn begin_step(&self) -> Step<'_, T> {
        let held = self.step.lock().await;
        self.adopt();
        Step {
            client: self,
            _held: held,
        }
    }

    /// Whether the definitions are due though no definition moved: the
    /// server's access version for the member (`server`, `None` from a
    /// server that sends none) is not the one they were taken under, or
    /// the replica's caller is not the one they were taken as. When the
    /// server's moved, the app is first asked who the member now is, and
    /// the engine it hands over is taken up here, inside the step, so the
    /// definitions are taken as the member the server describes.
    async fn access_moved(&self, server: Option<&str>) -> Result<bool, SyncError> {
        let (announced, caller) = self.access_differs(server).await?;
        if !announced {
            return Ok(caller);
        }
        if let Some(members) = &self.members {
            self.net(members.refresh()).await?;
            self.adopt();
        }
        Ok(true)
    }

    /// Whether the server's access version differs from the one the
    /// definitions were taken under, and whether the replica's caller does.
    async fn access_differs(&self, server: Option<&str>) -> Result<(bool, bool), SyncError> {
        let engine = self.engine();
        let taken = engine.definitions_access().await?;
        Ok((
            server.is_some_and(|version| taken.server.as_deref() != Some(version)),
            taken.caller.as_deref() != Some(engine.caller().access_version().as_str()),
        ))
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The app calls this when the device comes back online, so the next
    /// sync also asks which records the member lost access to meanwhile.
    pub fn reconnected(&self) {
        self.revoke.store(true, Ordering::Relaxed);
    }

    /// Brings the replica in line with the server: definitions when they
    /// moved, the revocation set after a reconnect, then the member's
    /// queued changes, then the server's.
    pub async fn sync_once(&self, context: MutationContext) -> Result<SyncReport, SyncError> {
        let _step = self.begin_step().await;
        let _marked = self.mark(SyncStep::CatchUp);
        self.sync_steps(context).await
    }

    async fn sync_steps(&self, context: MutationContext) -> Result<SyncReport, SyncError> {
        let mut report = SyncReport::default();
        let positions = self.engine().sync_positions().await?;
        // Without a position, the page starts at the oldest change kept,
        // which never expires.
        let probe = self.net(self.transport.changes(None, 1)).await?;
        // The server accepted the device's token: the offline lease renews,
        // which unlocks a replica that was locked (ADR 0024 §4).
        self.engine().record_contact().await?;
        let mut metadata_version = positions.metadata_version;
        // Definitions are taken again when one moved, and when the member's
        // access did with none moving: a role of theirs, or what a role
        // holds (ADR 0024, "Access that changes without a definition").
        let access = probe.access_version.as_deref();
        if self.access_moved(access).await?
            || metadata_version.is_none_or(|known| known < probe.metadata_version)
        {
            self.refresh_definitions(&mut report, access).await?;
            metadata_version = Some(metadata_version.map_or(probe.metadata_version, |known| {
                known.max(probe.metadata_version)
            }));
        }
        self.note_purges(probe.purges);
        // Members and roles change without the metadata version moving, so
        // every sync takes them again: two small reads.
        let directory = self.net(self.transport.directory()).await?;
        self.engine().apply_directory(&directory).await?;
        report.directory = Some((directory.members.len(), directory.roles.len()));
        self.take_workspace_settings(&mut report).await?;
        // The draft expiry, one small read: drafts sweep with the
        // workspace's setting (ADR 0036 §9).
        // A server that cannot answer it now leaves the expiry as it was:
        // drafts are no reason to fail the sync.
        match self.net(self.transport.draft_expiry_days()).await {
            Ok(Some(days)) => {
                if let Err(error) = self.engine().apply_remote_draft_settings(days).await {
                    tracing::warn!(%error, "the draft expiry was not taken");
                }
            }
            Ok(None) => {}
            Err(SyncError::Server { status, code }) => {
                tracing::warn!(status, %code, "the draft expiry was not read");
            }
            Err(SyncError::Protocol(error)) => {
                tracing::warn!(%error, "the draft expiry was not read");
            }
            Err(other) => return Err(other),
        }
        self.sync_appearance().await?;
        let reconnected = self.revoke.load(Ordering::Relaxed);
        if reconnected {
            report.revoked = self.revocations().await?;
            self.revoke.store(false, Ordering::Relaxed);
        }
        self.push(&mut report, context).await?;
        if positions.pulled.is_some() {
            // The full reading of an object the definitions marked, now or
            // at an earlier sync that did not finish it. It comes after the
            // push, so a reading that is cut off, or starts again at every
            // sync, never keeps the member's edits on the device. The first
            // sync reads every record below anyway.
            self.load_pending_records(&mut report, context).await?;
        }
        let pulled = match positions.pulled {
            Some(pulled) => Some(pulled),
            None => {
                // The first sync reads every record, then follows the log
                // from where it stood before.
                self.resync(&mut report, context).await?;
                self.engine()
                    .record_pull(probe.head, metadata_version.unwrap_or(0))
                    .await?;
                Some(probe.head)
            }
        };
        self.pull(pulled, metadata_version, &mut report, context)
            .await?;
        // Definitions the pull took, because they or the member's access
        // moved while this sync ran, may have narrowed what the member
        // reads: the revocation set is asked for before the sync ends,
        // not at the next one.
        // The set stays owed until the request for it succeeded.
        if self.revoke.load(Ordering::Relaxed) {
            report.revoked += self.revocations().await?;
            self.revoke.store(false, Ordering::Relaxed);
        }
        if self.pins_due(reconnected || report.definitions.is_some()) {
            report.pins_checked = true;
            // Pins only keep more on the device: one that fails never
            // stops the sync or the push of merged edits below.
            match self.keep_pinned(&mut report, context).await {
                Ok(()) => self.set_pins_at(Some((self.wall_clock)())),
                // A wipe, a refused token or the end of a wake's budget
                // stop the sync as anywhere else.
                Err(
                    error @ (SyncError::OutOfTime
                    | SyncError::WipeRequired
                    | SyncError::Unauthorized),
                ) => return Err(error),
                Err(error) => report.pins_failed = Some(pins_error_code(&error)),
            }
        }
        if !report.merged.is_empty() {
            // Merged edits push against the server's version straight away.
            self.push(&mut report, context).await?;
        }
        // On a device, drafts expire after each sync too (ADR 0036 §9),
        // revoked records' kept drafts included.
        // A sweep that fails is tried again at the next sync or when the
        // shell starts; it never fails this one.
        report.drafts_expired = match self.engine().sweep_local_drafts().await {
            Ok(expired) => expired,
            Err(error) => {
                tracing::warn!(%error, "drafts were not swept");
                0
            }
        };
        Ok(report)
    }

    /// One short sync for a device the OS woke in the background, after a
    /// push notification or a scheduled refresh (ADR 0024, "Continual
    /// sync"). Once `budget` runs out it stops between steps, or cuts off
    /// the request in flight, with [`SyncError::OutOfTime`]: everything
    /// stored before then stays stored, since positions move only once what
    /// they cover is, and the next sync carries on from there. A step that
    /// writes to the replica always finishes.
    pub async fn wake(
        &self,
        context: MutationContext,
        budget: Duration,
    ) -> Result<SyncReport, SyncError> {
        // The budget counts from now: waiting for the foreground loop's step
        // in flight spends it too. No foreground step starts until the wake
        // is done, so the deadline is the wake's alone.
        let deadline = tokio::time::Instant::now() + budget;
        let Ok(_step) = tokio::time::timeout_at(deadline, self.begin_step()).await else {
            return Err(SyncError::OutOfTime);
        };
        self.set_deadline(Some(deadline));
        // Cleared however the sync ends, including when the app drops it,
        // so later syncs run without a budget.
        let _clear = ClearDeadline(self);
        let _marked = self.mark(SyncStep::Wake);
        self.sync_steps(context).await
    }

    /// Asks for the revocation set at the next opportunity when the
    /// server purged records since this client last looked.
    fn note_purges(&self, purges: i64) {
        if let Ok(mut seen) = self.purges.lock() {
            if seen.is_some_and(|seen| seen != purges) {
                self.revoke.store(true, Ordering::Relaxed);
            }
            *seen = Some(purges);
        }
    }

    fn set_deadline(&self, deadline: Option<tokio::time::Instant>) {
        if let Ok(mut slot) = self.deadline.lock() {
            *slot = deadline;
        }
    }

    fn deadline(&self) -> Option<tokio::time::Instant> {
        self.deadline.lock().ok().and_then(|slot| *slot)
    }

    /// Stops a background sync between steps once its time is up. Steps
    /// that write to the replica always finish: cutting one off part-way
    /// could leave its transaction holding the database.
    fn check_time(&self) -> Result<(), SyncError> {
        match self.deadline() {
            Some(deadline) if tokio::time::Instant::now() >= deadline => Err(SyncError::OutOfTime),
            _ => Ok(()),
        }
    }

    /// A request to the server, cut off when a background sync's time is
    /// up. Requests hold no replica transaction, so stopping one is safe.
    /// The member's appearance (ADR 0047 §8): a choice made on the device
    /// is sent first, then the workspace's copy is taken, unless a newer
    /// choice was made here meanwhile. It is a preference: a server that
    /// refuses it, or has no such route, leaves the replica's copy as it is
    /// and the sync goes on.
    async fn sync_appearance(&self) -> Result<(), SyncError> {
        if !self.send_appearance().await? {
            return Ok(());
        }
        match self.net(self.transport.appearance()).await {
            Ok(server) => self.engine().take_appearance(server.as_ref()).await?,
            Err(error) => {
                appearance_skipped(Err(error))?;
            }
        }
        Ok(())
    }

    /// Sends a choice made on the device, if one waits. A foreground push
    /// sends it too, so it need not wait for the next sync (review on
    /// #428). `false` when the server would not take it.
    async fn send_appearance(&self) -> Result<bool, SyncError> {
        if let Some(kept) = self.engine().replica_appearance().await? {
            if kept.pending {
                if !appearance_skipped(self.net(self.transport.set_appearance(&kept.choice)).await)?
                {
                    return Ok(false);
                }
                self.engine().appearance_sent(&kept.choice).await?;
            }
        }
        Ok(true)
    }

    async fn net<R>(
        &self,
        request: impl Future<Output = Result<R, SyncError>>,
    ) -> Result<R, SyncError> {
        self.check_time()?;
        match self.deadline() {
            Some(deadline) => tokio::time::timeout_at(deadline, request)
                .await
                .unwrap_or(Err(SyncError::OutOfTime)),
            None => request.await,
        }
    }

    /// Keeps the replica in line while the app is in the foreground and
    /// online, until `stop` completes or an error the app must handle:
    /// - a sync first, then `GET /objects/changes/stream` held open from the
    ///   stored position, storing each change as it arrives and taking new
    ///   definitions when a `metadata` event announces them;
    /// - local changes ([`SyncClient::local_change`]) push after a short
    ///   pause, so a burst of edits goes as one request;
    /// - when the server ends the stream (every 15 minutes) or its position
    ///   expires, another sync runs, which also asks for the revocation set,
    ///   and the stream resumes.
    ///
    /// `observe` gets what each step did, including conflicts waiting for
    /// the member. A step that started (a sync, a push, storing a change)
    /// finishes before `stop` is honoured. A dropped connection ends the loop with
    /// [`SyncError::Transport`]; the app calls it again once online.
    pub async fn follow(
        &self,
        context: MutationContext,
        stop: impl Future<Output = ()>,
        mut observe: impl FnMut(&SyncReport),
    ) -> Result<(), SyncError> {
        tokio::pin!(stop);
        loop {
            // A sync that started finishes, so its report is never lost;
            // `stop` is checked between steps and while waiting.
            let report = self.sync_once(context).await?;
            observe(&report);
            let positions = self.engine().sync_positions().await?;
            let mut metadata_version = positions.metadata_version;
            let mut stream = match self.transport.stream(positions.pulled).await {
                Ok(stream) => stream,
                // The next sync reads every record again.
                Err(SyncError::PositionExpired) => continue,
                Err(error) => return Err(error),
            };
            let mut renew_at = tokio::time::Instant::now() + self.renew_every;
            loop {
                tokio::select! {
                    biased;
                    () = &mut stop => return Ok(()),
                    () = tokio::time::sleep_until(renew_at) => {
                        let _step = self.begin_step().await;
                        let _marked = self.mark(SyncStep::Renew);
                        // A stream that stays open says nothing about the
                        // device's token, so contact is confirmed with a
                        // request of its own.
                        let probe = self.net(self.transport.changes(None, 1)).await?;
                        self.engine().record_contact().await?;
                        renew_at = tokio::time::Instant::now() + self.renew_every;
                        // The stream announces a change of role as the
                        // server sees it happen, but a change to what a
                        // role holds only reaches a request of its own:
                        // this one. The sync that follows takes it up.
                        let (announced, _) =
                            self.access_differs(probe.access_version.as_deref()).await?;
                        if announced {
                            break;
                        }
                    }
                    () = self.handoff.0.handed.notified() => {
                        // The app reread the member's profile and their
                        // permissions or roles had changed: a sync takes
                        // the engine up and the definitions with it. A
                        // step that ended meanwhile took the engine up
                        // already, and the definitions are still due.
                        if self.handoff.waiting() || self.access_differs(None).await?.1 {
                            break;
                        }
                    }
                    () = self.changed.notified() => {
                        // Edits made during the pause go with this push.
                        tokio::select! {
                            biased;
                            () = &mut stop => return Ok(()),
                            () = tokio::time::sleep(self.push_pause) => {}
                        }
                        let _step = self.begin_step().await;
                        let _marked = self.mark(SyncStep::Push);
                        let mut report = SyncReport::default();
                        self.push(&mut report, context).await?;
                        // A choice of appearance made here goes now too.
                        self.send_appearance().await?;
                        observe(&report);
                    }
                    event = stream.next() => match event {
                        // The server ended the stream: sync again, which
                        // re-checks access, then resume.
                        None | Some(Ok(StreamEvent::Expired)) => {
                            self.reconnected();
                            break;
                        }
                        Some(Err(SyncError::PositionExpired)) => break,
                        Some(Err(error)) => return Err(error),
                        Some(Ok(StreamEvent::Metadata { version, access_version })) => {
                            let _step = self.begin_step().await;
                            let _marked = self.mark(SyncStep::Definitions);
                            let mut version = version;
                            let mut access_version = access_version;
                            // A stream names the member's access with the
                            // permissions its request began with, so its
                            // label may be one no request would give. It
                            // only says that their access moved: what to
                            // is asked with a request of the device's own,
                            // and only that answer is ever kept.
                            if self.access_differs(access_version.as_deref()).await?.0 {
                                let probe = self.net(self.transport.changes(None, 1)).await?;
                                self.engine().record_contact().await?;
                                version = version.max(probe.metadata_version);
                                access_version = probe.access_version;
                            }
                            let access = access_version.as_deref();
                            if self.access_moved(access).await?
                                || metadata_version.is_none_or(|known| known < version)
                            {
                                let version = metadata_version.map_or(version, |known| known.max(version));
                                let mut report = SyncReport::default();
                                self.refresh_definitions(&mut report, access).await?;
                                // The member's edits go before any full
                                // reading the definitions asked for.
                                self.push(&mut report, context).await?;
                                self.load_pending_records(&mut report, context).await?;
                                // A settings change moves the metadata
                                // version too.
                                self.take_workspace_settings(&mut report).await?;
                                // Still owed, to the next sync, when
                                // the request for it fails.
                                if self.revoke.load(Ordering::Relaxed) {
                                    report.revoked = self.revocations().await?;
                                    self.revoke.store(false, Ordering::Relaxed);
                                }
                                metadata_version = Some(version);
                                let pulled = self.engine().sync_positions().await?.pulled;
                                self.engine()
                                    .record_pull(pulled.unwrap_or(0), version)
                                    .await?;
                                observe(&report);
                            }
                        }
                        Some(Ok(StreamEvent::Change(entry))) => {
                            let _step = self.begin_step().await;
                            let _marked = self.mark(SyncStep::PullChange);
                            let mut report = SyncReport::default();
                            self.pull_record(&entry.object, &entry.record, &mut report, context)
                                .await?;
                            self.engine()
                                .record_pull(entry.position, metadata_version.unwrap_or(0))
                                .await?;
                            if !report.merged.is_empty() {
                                self.push(&mut report, context).await?;
                            }
                            observe(&report);
                        }
                    },
                }
            }
        }
    }

    /// Settles a record with the member's choices, against the server's
    /// copy as it is now. The changes the member keeps push with the next
    /// sync.
    pub async fn settle(
        &self,
        api_name: &str,
        public_id: &str,
        choices: &Choices,
        context: MutationContext,
    ) -> Result<Record, SyncError> {
        let Some(body) = self.net(self.transport.record(api_name, public_id)).await? else {
            // The member can no longer read it on the server.
            self.engine()
                .forget_remote(api_name, &[public_id.to_owned()])
                .await?;
            return Err(SyncError::Engine(ObjectError::NotFound));
        };
        let remote = remote_record(&body)?;
        Ok(self
            .engine()
            .settle(api_name, &remote, choices, context)
            .await?)
    }

    /// Takes the server's definitions. Objects the member can read only
    /// now have records the log already passed while they were hidden, and
    /// a permission change leaves no log entry, so the replica marks them
    /// for a full reading: [`Self::load_pending_records`], which the caller
    /// runs once the member's edits are pushed. The revocation set is asked
    /// for next, since access may have narrowed too.
    ///
    /// `access` is the member's access version the server sent with what
    /// called for the definitions. It is stored once they are applied, with
    /// the caller they were taken as, so a device that stops in between
    /// takes them again. Had the member's access moved once more while they
    /// were read, the next page or probe says so and they are taken again.
    async fn refresh_definitions(
        &self,
        report: &mut SyncReport,
        access: Option<&str>,
    ) -> Result<(), SyncError> {
        let applied = self.take_definitions().await?;
        self.engine().record_definitions_access(access).await?;
        report.definitions = Some(applied);
        self.revoke.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// Reads in full the records of every object the replica marked when it
    /// took the definitions: one it newly holds, whose records the change
    /// log has already passed, or one whose notes were turned back on,
    /// which leaves no log entry and changes no record's version (ADR 0051
    /// §4), or one that gained a field whose values the device holds none
    /// of (ADR 0024). The mark goes only once every page is stored, so a
    /// sync cut off on the way reads again at the next one, after its push
    /// and before its pull moves the position on.
    async fn load_pending_records(
        &self,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        for object in self.engine().pending_record_loads().await? {
            match self.resync_object(&object, report, context).await {
                Ok(()) => {}
                // The member lost the object, or the server no longer has
                // it: there is nothing left to read, and the next taking of
                // definitions retires it on the device. Any other failure
                // stops the sync and the mark stays for the next one.
                Err(SyncError::Server {
                    status: 403 | 404, ..
                }) => self.engine().finish_record_load(&object).await?,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    async fn held_objects(&self) -> Result<BTreeSet<String>, SyncError> {
        Ok(self
            .engine()
            .list_objects()
            .await?
            .into_iter()
            .map(|(object, _)| object.api_name)
            .collect())
    }

    async fn take_definitions(&self) -> Result<DefinitionsApplied, SyncError> {
        // The assistant policy (ADR 0034 §4) once for every object. A server
        // that does not show it leaves assistant access off on the device.
        let (settings, mut policies) = match self.net(self.transport.assistant_policy()).await? {
            Some(body) => crate::wire::assistant_policy(&body)?,
            None => Default::default(),
        };
        let mut objects = Vec::new();
        for listed in self.net(self.transport.objects()).await? {
            let Some(api_name) = listed.get("api_name").and_then(|name| name.as_str()) else {
                return Err(SyncError::protocol("an object has `api_name`"));
            };
            // Gone since the list was read: it is retired with the rest.
            let Some(described) = self.net(self.transport.describe(api_name)).await? else {
                continue;
            };
            let rules = self.net(self.transport.validation_rules(api_name)).await?;
            let actions = self.net(self.transport.quick_actions(api_name)).await?;
            let automations = self
                .net(self.transport.before_save_automations(api_name))
                .await?;
            let mut object = remote_object(&described, rules.as_deref(), actions.as_deref())?;
            object.automations = automations.as_deref().map(crate::wire::remote_automations);
            object.assistant = policies.remove(api_name);
            objects.push(object);
        }
        Ok(self
            .engine()
            .apply_remote_definitions_with(&objects, Some(settings))
            .await?)
    }

    /// The workspace's settings (its time zone, default theme, address
    /// lookup and the rest), asked for with the version the replica holds,
    /// so the server sends them only when they changed. A server that does
    /// not serve them leaves the replica's as they are, which is the
    /// default until a server sends them. The device never changes them
    /// itself: they change on the server.
    async fn take_workspace_settings(&self, report: &mut SyncReport) -> Result<(), SyncError> {
        let known = self.engine().workspace_settings().await?.version;
        let Some(body) = self.net(self.transport.workspace_settings(known)).await? else {
            return Ok(());
        };
        let settings = crate::wire::workspace_settings(&body)?;
        if self
            .engine()
            .apply_remote_workspace_settings(&settings)
            .await?
        {
            report.workspace_settings = Some(settings.version);
        }
        Ok(())
    }

    /// Forgets the records the member can no longer read. What the answers
    /// name goes together, so a restore is told of once however many
    /// requests it took to ask; when one of them fails, what the others
    /// named still goes.
    async fn revocations(&self) -> Result<usize, SyncError> {
        let manifest = self.engine().replica_manifest().await?;
        let mut revoked: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut failed = None;
        let mut chunk: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut size = 0;
        // Owned pairs: a borrowed iterator held across the awaits below
        // would keep the sync's future from being `Send`.
        let ids: Vec<(String, String)> = manifest
            .into_iter()
            .flat_map(|(object, ids)| ids.into_iter().map(move |id| (object.clone(), id)))
            .collect();
        let mut pending = ids.into_iter().peekable();
        while let Some((object, id)) = pending.next() {
            chunk.entry(object).or_default().push(id);
            size += 1;
            if size == MANIFEST_MAX || pending.peek().is_none() {
                match self.net(self.transport.revocations(&chunk)).await {
                    Ok(answer) => {
                        for (object, ids) in answer {
                            revoked.entry(object).or_default().extend(ids);
                        }
                    }
                    Err(error) => {
                        failed = Some(error);
                        break;
                    }
                }
                chunk.clear();
                size = 0;
            }
        }
        let forgotten = self.engine().forget_revoked(&revoked).await?;
        failed.map_or(Ok(forgotten), Err)
    }

    /// Whether this sync asks for the device pins: when `asked`, the first
    /// time, or once `pins_every` has passed since they were last taken by
    /// the wall clock, which keeps counting while the phone sleeps. A clock
    /// set back before the last time asks too, rather than wait.
    fn pins_due(&self, asked: bool) -> bool {
        let last = *self
            .pins_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = (self.wall_clock)();
        asked
            || last.is_none_or(|at| {
                now.duration_since(at)
                    .map_or(true, |passed| passed >= self.pins_every)
            })
    }

    fn set_pins_at(&self, at: Option<std::time::SystemTime>) {
        *self
            .pins_at
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = at;
    }

    /// Fetches the records the member's device pins keep that the replica
    /// does not hold (ADR 0041 §8), through the record API as any pulled
    /// record is, so sharing decides as it always does. The server names
    /// only records the member may read; one they lose leaves with the
    /// revocation set like any other.
    async fn keep_pinned(
        &self,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        self.check_time()?;
        let Some(pinned) = self.net(self.transport.pinned()).await? else {
            return Ok(());
        };
        let held = self.engine().replica_manifest().await?;
        for (object, ids) in pinned {
            let known: BTreeSet<&str> = held
                .get(&object)
                .map(|ids| ids.iter().map(String::as_str).collect())
                .unwrap_or_default();
            let missing: Vec<String> = ids
                .into_iter()
                .filter(|id| !known.contains(id.as_str()))
                .collect();
            for id in missing {
                let before = report.pulled;
                self.pull_record(&object, &id, report, context).await?;
                report.pinned += report.pulled - before;
            }
        }
        Ok(())
    }

    /// Sends the queue until it is empty, or until a request stores
    /// nothing and settles nothing, so a change the server keeps refusing
    /// waits for the member instead of looping. Then the saves to the
    /// phone's Contacts, once the records they name have reached the
    /// server.
    async fn push(
        &self,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        self.push_records(report, context).await?;
        self.send_device_contacts_exports().await
    }

    async fn push_records(
        &self,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        for _ in 0..PUSH_ROUNDS_MAX {
            self.check_time()?;
            let batch = self.engine().push_queue().await?;
            if batch.is_empty() {
                return Ok(());
            }
            let answers = self.send(&batch).await?;
            let taken = self
                .engine()
                .take_push_answers(&batch, &answers, context)
                .await?;
            let mut progress = !taken.stored.is_empty();
            for (object, public_id, code) in taken.failed.clone() {
                if code != VERSION_CONFLICT {
                    continue;
                }
                if let Some(body) = self.net(self.transport.record(&object, &public_id)).await? {
                    let remote = remote_record(&body)?;
                    progress |= self.resolve(&object, &remote, report, context).await?;
                }
            }
            report.pushed.push(taken);
            if !progress {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Sends the saves to the phone's Contacts the replica keeps (ADR 0052
    /// §4), oldest first, for the server's audit trail, each with its own
    /// id so one sent again is recorded once, and forgets each one the
    /// server recorded. It runs after the records are pushed, and a save
    /// whose record the server does not have yet waits on the device
    /// (`ObjectService::device_contacts_exports`).
    ///
    /// - One the server can never record (refused as invalid: a time too
    ///   old) is forgotten, with a warning, so it does not block the rest.
    /// - Any other refusal (the workspace does not allow Add to Contacts
    ///   now, too many at once, a server error) keeps it and the rest for
    ///   the next sync, with a warning, and the sync carries on: the
    ///   records are already pushed and the pull still runs.
    /// - A lost connection fails the sync, as any request does.
    async fn send_device_contacts_exports(&self) -> Result<(), SyncError> {
        for export in self.engine().device_contacts_exports().await? {
            match self
                .net(self.transport.device_contacts_export(&export))
                .await
            {
                Ok(()) => {}
                Err(SyncError::Server { status, code }) if matches!(status, 400 | 404 | 422) => {
                    tracing::warn!(status, %code, "a save to Contacts could not be audited");
                }
                Err(SyncError::Server { status, code }) => {
                    tracing::warn!(status, %code, "saves to Contacts wait for the next sync");
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
            self.engine().device_contacts_export_sent(export.id).await?;
        }
        Ok(())
    }

    async fn send(&self, batch: &PushBatch) -> Result<BTreeMap<String, PushAnswer>, SyncError> {
        let mut answers = BTreeMap::new();
        for result in self.net(self.transport.composite(&batch.request())).await? {
            let answer = if (200..300).contains(&result.status) {
                PushAnswer::Done(Box::new(remote_record(&result.body)?))
            } else {
                PushAnswer::Failed {
                    status: result.status,
                    code: problem_code(&result.body),
                }
            };
            answers.insert(result.reference, answer);
        }
        Ok(answers)
    }

    /// Merges a server copy with the member's unpushed edits: on its own
    /// when no field needs a choice, otherwise reported for the member.
    /// Whether it merged.
    async fn resolve(
        &self,
        object: &str,
        remote: &RemoteRecord,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<bool, SyncError> {
        // A record whose changes go step by step (ADR 0041 §8) takes a copy
        // holding its first step as that step's lost answer, and carries
        // its steps on over a server edit to other fields, rather than
        // merging them into one update.
        match self.engine().take_step_fetch(object, remote).await? {
            StepFetch::Answered => {
                report
                    .conflicts
                    .retain(|pending| pending.public_id != remote.public_id);
                return Ok(true);
            }
            StepFetch::Rebased => {
                report
                    .merged
                    .push((object.to_owned(), remote.public_id.clone()));
                report
                    .conflicts
                    .retain(|pending| pending.public_id != remote.public_id);
                return Ok(true);
            }
            StepFetch::NoStep | StepFetch::Overlaps => {}
        }
        let merge = self.engine().merge_remote(object, remote).await?;
        if merge.is_automatic() {
            self.engine()
                .settle(object, remote, &Choices::default(), context)
                .await?;
            report
                .merged
                .push((object.to_owned(), remote.public_id.clone()));
            report
                .conflicts
                .retain(|pending| pending.public_id != remote.public_id);
            return Ok(true);
        }
        // Held for the member's review (ADR 0036 slice 2), which settles it
        // later, offline too, against this copy.
        self.engine().hold_conflict(object, remote).await?;
        report
            .conflicts
            .retain(|pending| pending.public_id != remote.public_id);
        report.conflicts.push(PendingConflict {
            object: object.to_owned(),
            public_id: remote.public_id.clone(),
            merge,
        });
        Ok(false)
    }

    /// Follows the change log from `after`, taking new definitions first
    /// whenever a page was read under newer ones.
    async fn pull(
        &self,
        mut after: Option<i64>,
        mut metadata_version: Option<i64>,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        loop {
            self.check_time()?;
            let page = match self.net(self.transport.changes(after, PAGE)).await {
                Ok(page) => page,
                Err(SyncError::PositionExpired) => {
                    let probe = self.net(self.transport.changes(None, 1)).await?;
                    // Records are read again under the definitions they
                    // were made under, and their version is stored with
                    // the pull.
                    let access = probe.access_version.as_deref();
                    if self.access_moved(access).await?
                        || metadata_version.is_none_or(|known| known < probe.metadata_version)
                    {
                        self.refresh_definitions(report, access).await?;
                        // Before the version is recorded as taken: a
                        // settings change moves it too.
                        self.take_workspace_settings(report).await?;
                    }
                    self.resync(report, context).await?;
                    self.engine()
                        .record_pull(probe.head, probe.metadata_version)
                        .await?;
                    after = Some(probe.head);
                    metadata_version = Some(probe.metadata_version);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let access = page.access_version.as_deref();
            if self.access_moved(access).await?
                || metadata_version.is_none_or(|known| known < page.metadata_version)
            {
                self.refresh_definitions(report, access).await?;
                // This sync has pushed already, and the records are read
                // before the position moves past them.
                self.load_pending_records(report, context).await?;
                // The settings may have moved it since this sync took them,
                // and the version is about to be recorded as taken.
                self.take_workspace_settings(report).await?;
                metadata_version = Some(page.metadata_version);
            }
            // Each record once a page, as the server has it now.
            let mut seen = BTreeSet::new();
            for entry in &page.entries {
                if seen.insert((entry.object.as_str(), entry.record.as_str())) {
                    self.pull_record(&entry.object, &entry.record, report, context)
                        .await?;
                }
            }
            self.engine()
                .record_pull(page.next_after, page.metadata_version)
                .await?;
            if page.next_after >= page.head || Some(page.next_after) == after {
                return Ok(());
            }
            after = Some(page.next_after);
        }
    }

    async fn pull_record(
        &self,
        object: &str,
        public_id: &str,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        self.check_time()?;
        // Not visible: the revocation set removes it if the device holds it.
        let Some(body) = self.net(self.transport.record(object, public_id)).await? else {
            return Ok(());
        };
        self.store(object, &remote_record(&body)?, report, context)
            .await
    }

    async fn store(
        &self,
        object: &str,
        remote: &RemoteRecord,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        match self.engine().apply_remote(object, remote, None).await {
            Ok(Applied::Inserted(_) | Applied::Updated(_)) => report.pulled += 1,
            Ok(Applied::Unchanged(_)) => {}
            Ok(Applied::Conflict(_)) => {
                self.resolve(object, remote, report, context).await?;
            }
            // An object the replica does not hold, such as one the member
            // cannot read.
            Err(ObjectError::NotFound) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    /// Reads every record of every object the replica holds, tombstones
    /// included.
    async fn resync(
        &self,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        report.resynced = true;
        for object in self.held_objects().await? {
            self.resync_object(&object, report, context).await?;
        }
        Ok(())
    }

    /// Reads every record of one object, tombstones included, then forgets
    /// any mark asking for that.
    async fn resync_object(
        &self,
        object: &str,
        report: &mut SyncReport,
        context: MutationContext,
    ) -> Result<(), SyncError> {
        let mut cursor: Option<String> = None;
        loop {
            self.check_time()?;
            let page = self
                .net(self.transport.records_page(object, cursor.as_deref()))
                .await?;
            for body in &page.records {
                self.store(object, &remote_record(body)?, report, context)
                    .await?;
            }
            match page.next_cursor {
                Some(next) if Some(&next) != cursor.as_ref() => cursor = Some(next),
                _ => break,
            }
        }
        // Every page is stored: a mark asking for this reading is done.
        self.engine().finish_record_load(object).await?;
        Ok(())
    }
}

/// Whether a request for the member's appearance went through. A server
/// that refuses it, or answers in a shape this device cannot read, skips it
/// (`false`); other failures stop the sync as before.
fn appearance_skipped(result: Result<(), SyncError>) -> Result<bool, SyncError> {
    match result {
        Err(SyncError::Server { status, code }) => {
            tracing::debug!(status, %code, "the member's appearance was not synced");
            Ok(false)
        }
        Err(SyncError::Protocol(error)) => {
            tracing::debug!(%error, "the member's appearance was not synced");
            Ok(false)
        }
        other => other.map(|()| true),
    }
}

/// A stable code for why the device pins failed, for [`SyncReport`].
fn pins_error_code(error: &SyncError) -> String {
    match error {
        SyncError::Server { code, .. } => code.clone(),
        SyncError::Transport(_) => "sync.transport".to_owned(),
        SyncError::Protocol(_) => "sync.protocol".to_owned(),
        SyncError::PositionExpired => "changes.position_expired".to_owned(),
        SyncError::Engine(_) => "sync.engine".to_owned(),
        SyncError::WipeRequired => "auth.device_wipe_required".to_owned(),
        SyncError::Unauthorized => "auth.unauthorized".to_owned(),
        SyncError::OutOfTime => "sync.out_of_time".to_owned(),
    }
}
