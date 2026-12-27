//! Where an address without coordinates is (ADR 0046 §4.4): the device
//! looks its text up in the platform's own maps, for its own member, and
//! keeps the answer in the workspace's encrypted file for a few days, so a
//! map and the arrival prompt work for it, also offline.
//!
//! Coordinates saved with an address always win and are never looked up.
//! For any other address this service answers a position it keeps, or why
//! there is none, and looks the missing ones up:
//!
//! - **Only when something needs it.** The map the member opened
//!   ([`crate::maps`]) and the arrival prompt they turned on
//!   ([`crate::arrival`]) ask for the records they show; nothing else does,
//!   and nothing is looked up ahead of them.
//! - **Only with a yes** of its own to looking up saved addresses on this
//!   platform ([`platform_objects::AddressLookup::saved`]). A yes to looking
//!   up what members type is none to this, and neither is no decision.
//! - **Only what the member may read**, read through the engine as the
//!   member, once more just before it is sent and before it is kept, and
//!   only for records of the coming days that are not finished.
//! - **Only in front, one at a time**, at most [`MAX_WAITING`] waiting, under
//!   the shell's own pause, rate and daily cap ([`PositionSource`]). Maps
//!   that cannot be reached hold all of them back, not one after another.
//! - **Only an honest answer** is a position ([`found::judge`]).
//! - **Kept no longer than needed**: gone after [`KEEP_DAYS`] days, when the
//!   day of a finished record ends, when the record is deleted, moved, given
//!   coordinates or another address, or no longer the member's to read, when lookup is turned
//!   off, and with the workspace. A finished record stays on the map of its
//!   day, but nothing is looked up for it any more.
//!
//! No position reaches the engine, a record, the page, an export or a log.
//! Without a [`PositionSource`] nothing is looked up or answered: an address
//! without coordinates has no position, as before.

pub mod found;
pub mod store;

pub use found::Found;

use chrono::{DateTime, Duration as Span, Utc};
use platform_objects::record_places::{AddressPath, RecordAddress};
use platform_objects::{ObjectError, ObjectService};
use platform_storage::sqlite::SqliteTenantDatabases;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use store::{Key, Table};
use tokio::time::Instant;
use uuid::Uuid;

/// The most days a position is kept, and how many days from today on a
/// record may be for its address to be looked up.
pub const KEEP_DAYS: i64 = 7;
/// How long it is remembered that nothing was found for an address.
pub const KEEP_NOTHING_HOURS: i64 = 24;
/// The most lookups waiting at once. The rest wait to be asked for again,
/// which each answer does.
pub const MAX_WAITING: usize = 20;

/// Why a lookup was not answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotLookedUp {
    /// Address lookup is off for the workspace.
    Off,
    /// Too many in the last second: the same one may be asked again soon.
    TooFast,
    /// Today's are used up.
    DailyLimit,
    /// The maps cannot be asked now, whatever the address: there is no
    /// connection, they do not answer, or they were asked too often.
    Unreachable,
    /// The maps answered with an error for this one.
    Failed,
}

/// The platform's maps, behind the shell's own pause, rate and daily cap.
#[async_trait::async_trait]
pub trait PositionSource: Send + Sync {
    /// The platform whose setting decides: `ios`, `android` or `web`.
    fn platform(&self) -> &'static str;
    /// The least time between two lookups.
    fn pause(&self) -> Duration;
    async fn find(&self, text: &str) -> Result<Option<Found>, NotLookedUp>;
}

/// What a lookup answered, as it is kept.
#[derive(Clone, Copy, PartialEq)]
enum Kept {
    At {
        latitude: f64,
        longitude: f64,
        precise: bool,
    },
    /// Nothing honest was found.
    Nothing,
}

/// Says not where, wherever it is logged.
impl fmt::Debug for Kept {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At { precise, .. } => write!(formatter, "At {{ precise: {precise} }}"),
            Self::Nothing => formatter.write_str("Nothing"),
        }
    }
}

fn is_fresh(kept: &Kept, at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    let most = match kept {
        Kept::At { .. } => Span::days(KEEP_DAYS),
        Kept::Nothing => Span::hours(KEEP_NOTHING_HOURS),
    };
    at <= now && now - at < most
}

/// Whose address is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub object: String,
    pub record: String,
    pub path: AddressPath,
}

/// Why an address has no position now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// It is being looked up, or is about to be.
    Looking,
    /// Nothing was found that is surely this address.
    NotFound,
    /// It could not be looked up yet; it is tried again.
    Waiting,
    /// The workspace has address lookup off.
    Off,
    /// Nobody has decided about address lookup for this workspace.
    Undecided,
}

/// What is known of where an address is.
#[derive(Clone, Copy, PartialEq)]
pub enum Known {
    At {
        latitude: f64,
        longitude: f64,
        /// Whether it is the address's own door, and not only its street.
        precise: bool,
    },
    Missing(Missing),
}

/// Says not where, wherever it is logged.
impl fmt::Debug for Known {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::At { precise, .. } => write!(formatter, "At {{ precise: {precise} }}"),
            Self::Missing(why) => write!(formatter, "Missing({why:?})"),
        }
    }
}

/// The times the service keeps, so tests can set their own.
#[derive(Clone)]
pub struct Timing {
    pub clock: Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    /// How long after the first, second, third and any later failure in a
    /// row an address is tried again, and any address once the maps could
    /// not be reached.
    pub retry: [Duration; 4],
    /// How long after the daily cap is reached another is tried.
    pub limited: Duration,
    /// How often what is kept is gone through while a workspace is open.
    pub sweep: Duration,
    /// How long after a change it is, once for a burst of them.
    pub settle: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            clock: Arc::new(Utc::now),
            retry: [30, 120, 600, 1800].map(Duration::from_secs),
            limited: Duration::from_secs(3600),
            sweep: Duration::from_secs(3600),
            settle: Duration::from_millis(300),
        }
    }
}

struct Waiting {
    key: Key,
    digest: String,
}

struct Failure {
    times: usize,
    until: Instant,
}

#[derive(Default)]
struct State {
    engine: Option<ObjectService>,
    table: Option<Table>,
    /// Counts the sessions: a lookup begun in one is never kept in another.
    session: u64,
    /// Whether the app is in front. Until the phone says so, it is not.
    front: bool,
    waiting: VecDeque<Waiting>,
    /// The address being looked up now, by digest.
    current: Option<String>,
    working: bool,
    failed: HashMap<String, Failure>,
    /// Until when nothing is looked up, whatever the address.
    held: Option<Instant>,
    /// How often in a row the maps could not be reached.
    unreached: usize,
}

type Listener = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    source: Mutex<Option<Arc<dyn PositionSource>>>,
    timing: Mutex<Timing>,
    listeners: Mutex<Vec<Listener>>,
    /// Reads of the workspace hold it; closing one waits for them. It is
    /// not held while the maps answer.
    gate: tokio::sync::RwLock<()>,
    /// Told when a workspace closes: what is being read or written is given
    /// up then, since a write may wait seconds for another's.
    ended: tokio::sync::watch::Sender<u64>,
    sweeping: AtomicBool,
    /// Held while an answer is kept and while what is kept is gone through,
    /// which would otherwise delete an answer that came after it looked.
    order: tokio::sync::Mutex<()>,
}

/// The shell's positions service: one for the app's lifetime.
#[derive(Clone, Default)]
pub struct PositionService(Arc<Inner>);

impl fmt::Debug for PositionService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PositionService")
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// How long after too many lookups in a second the next is tried.
const TOO_FAST: Duration = Duration::from_secs(1);
/// How long closing a workspace waits to delete what is kept.
const FORGET: Duration = Duration::from_millis(500);

/// Names an address as it is looked up, in one workspace.
fn digest(workspace: Uuid, text: &str) -> String {
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    context.update(workspace.as_bytes());
    context.update(text.as_bytes());
    context
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What the lookup setting says for `platform`.
async fn setting(engine: &ObjectService, platform: &str) -> Result<Option<bool>, ObjectError> {
    let settings = engine.workspace_settings().await?;
    Ok(settings.address_lookup.saved(platform))
}

/// What the worker does after one lookup.
enum Next {
    /// Goes on, and says that something changed.
    Told,
    /// Tries the same one again after a while.
    Again,
    /// Nothing more can be looked up now.
    Stop,
}

impl PositionService {
    /// Looks addresses up through `source` from now on.
    pub fn set_source(&self, source: Arc<dyn PositionSource>) {
        *locked(&self.0.source) = Some(source);
    }

    /// For tests that set the clock and the waits.
    pub fn set_timing(&self, timing: Timing) {
        *locked(&self.0.timing) = timing;
    }

    /// Calls `changed` whenever an address may have got a position, or
    /// another reason for having none.
    pub(crate) fn listen(&self, changed: impl Fn() + Send + Sync + 'static) {
        locked(&self.0.listeners).push(Box::new(changed));
    }

    fn changed(&self) {
        for listener in locked(&self.0.listeners).iter() {
            listener();
        }
    }

    fn source(&self) -> Option<Arc<dyn PositionSource>> {
        locked(&self.0.source).clone()
    }

    fn timing(&self) -> Timing {
        locked(&self.0.timing).clone()
    }

    fn now(&self) -> DateTime<Utc> {
        let clock = locked(&self.0.timing).clock.clone();
        clock()
    }

    /// The file `workspace` lives in, told before it opens.
    pub fn kept_in(&self, workspace: Uuid, files: Arc<SqliteTenantDatabases>) {
        locked(&self.0.state).table = Some(Table::new(workspace, files));
    }

    /// A workspace opened: `engine` reads it as its member. The open one
    /// also gets a new engine when its member's profile changes.
    pub fn opened(&self, engine: ObjectService) {
        let session = {
            let mut state = locked(&self.0.state);
            let whose = |engine: &ObjectService| {
                let caller = engine.caller();
                (caller.tenant_id(), caller.user_id())
            };
            let same = state.engine.as_ref().map(whose) == Some(whose(&engine));
            state.engine = Some(engine);
            if same {
                None
            } else {
                state.session += 1;
                state.waiting.clear();
                state.failed.clear();
                state.held = None;
                Some(state.session)
            }
        };
        self.ask_sweep();
        if let (Some(session), Ok(runtime)) = (session, tokio::runtime::Handle::try_current()) {
            let service = Arc::downgrade(&self.0);
            let every = self.timing().sweep;
            runtime.spawn(async move {
                loop {
                    tokio::time::sleep(every).await;
                    let Some(service) = service.upgrade().map(Self) else {
                        return;
                    };
                    if locked(&service.0.state).session != session {
                        return;
                    }
                    service.sweep().await;
                }
            });
        }
    }

    /// No workspace is open from now on.
    pub fn closed(&self) {
        let _ = self.close();
    }

    fn close(&self) -> Option<Table> {
        let mut state = locked(&self.0.state);
        state.session += 1;
        state.engine = None;
        state.waiting.clear();
        state.failed.clear();
        self.0.ended.send_modify(|ended| *ended += 1);
        state.table.take()
    }

    /// What `work` comes to, or `None` when the workspace closes first.
    async fn while_open<T>(&self, work: impl std::future::Future<Output = T>) -> Option<T> {
        let mut ended = self.0.ended.subscribe();
        tokio::select! {
            biased;
            _ = ended.changed() => None,
            done = work => Some(done),
        }
    }

    /// Waits for the reads that began before [`Self::closed`].
    pub async fn drained(&self) {
        drop(self.0.gate.write().await);
    }

    /// The member closes the workspace, whose file stays: nothing is kept in
    /// it, since nobody may open it again to delete what is out of date. A
    /// close waits for nobody else's write, so what could not be deleted at
    /// once goes when the file next opens after its time.
    pub async fn forget(&self) {
        let table = self.close();
        self.drained().await;
        let Some(table) = table else { return };
        let delete = async {
            if table.rows().await?.is_empty() {
                return Ok(());
            }
            table.clear().await
        };
        match tokio::time::timeout(FORGET, delete).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(%error, "looked-up positions were not deleted"),
            Err(_) => tracing::warn!("looked-up positions were not deleted in time"),
        }
    }

    /// Whether the app is in front now. Lookups begin only while it is.
    /// Coming back asks again for what waits, and what failed keeps its time.
    pub fn front(&self, front: bool) {
        {
            let mut state = locked(&self.0.state);
            if state.front == front {
                return;
            }
            state.front = front;
            if !front {
                state.waiting.clear();
                return;
            }
        }
        self.ask_sweep();
        self.changed();
    }

    /// The member asked to try again, or is back online.
    pub fn retry(&self) {
        let mut state = locked(&self.0.state);
        state.failed.clear();
        state.held = None;
        state.unreached = 0;
    }

    /// The address `wanted` as the member reads it now.
    async fn read(
        &self,
        engine: &ObjectService,
        key: &Key,
    ) -> Result<Option<RecordAddress>, ObjectError> {
        let manifests = manifests();
        let plugins: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
        engine
            .record_address(
                &plugins,
                &key.object,
                &key.record,
                &key.path,
                self.now(),
                KEEP_DAYS,
            )
            .await
    }

    /// Whether somebody decided that saved addresses may be looked up for
    /// `engine`'s workspace on this device: a yes, not only the default.
    pub(crate) async fn allowed(&self, engine: &ObjectService) -> bool {
        let Some(source) = self.source() else {
            return false;
        };
        let _reading = self.0.gate.read().await;
        matches!(setting(engine, source.platform()).await, Ok(Some(true)))
    }

    /// Where each of `wanted` is, or why that is not known; `None` for one
    /// with coordinates of its own, without an address, or on a device that
    /// looks nothing up. What is missing is looked up, if it may be, and the
    /// listeners told.
    pub(crate) async fn places(
        &self,
        engine: &ObjectService,
        wanted: &[Wanted],
    ) -> Vec<Option<Known>> {
        self.while_open(self.places_now(engine, wanted))
            .await
            .unwrap_or_else(|| vec![None; wanted.len()])
    }

    async fn places_now(&self, engine: &ObjectService, wanted: &[Wanted]) -> Vec<Option<Known>> {
        let nothing = || vec![None; wanted.len()];
        let Some(source) = self.source() else {
            return nothing();
        };
        let _reading = self.0.gate.read().await;
        // Of the workspace open now: what is read of it is written back only
        // while it still is.
        let (table, session) = {
            let state = locked(&self.0.state);
            (state.table.clone(), state.session)
        };
        let Some(table) = table.filter(|table| table.workspace() == engine.caller().tenant_id())
        else {
            return nothing();
        };
        let Ok(decision) = setting(engine, source.platform()).await else {
            return nothing();
        };
        let mut known = Vec::with_capacity(wanted.len());
        let mut unread = false;
        for wanted in wanted {
            let key = Key {
                object: wanted.object.clone(),
                record: wanted.record.clone(),
                path: wanted.path.clone(),
            };
            known.push(
                match self.place(engine, &table, session, decision, key).await {
                    Ok(known) => known,
                    Err(error) => {
                        tracing::debug!(%error, "a position was not read");
                        unread = true;
                        Some(Known::Missing(Missing::Waiting))
                    }
                },
            );
        }
        if unread {
            self.tell_after(self.timing().retry[0], session);
        }
        self.work(source);
        known
    }

    async fn place(
        &self,
        engine: &ObjectService,
        table: &Table,
        session: u64,
        decision: Option<bool>,
        key: Key,
    ) -> Result<Option<Known>, Box<dyn std::error::Error + Send + Sync>> {
        let missing = |why| Ok(Some(Known::Missing(why)));
        let Some(read) = self.read(engine, &key).await? else {
            return Ok(None);
        };
        if read.at().is_some() || platform_objects::address::lines(&read.address).is_empty() {
            return Ok(None);
        }
        if !read.coming && !read.finished_of_today {
            return Ok(None);
        }
        match decision {
            Some(true) => {}
            // One that is finished is not looked up in any case.
            _ if !read.coming => return Ok(None),
            Some(false) => return missing(Missing::Off),
            None => return missing(Missing::Undecided),
        }
        let Some(text) = found::looked_up(&read.address) else {
            return missing(Missing::NotFound);
        };
        let digest = digest(table.workspace(), &text);
        if let Some((kept, taken_over)) = table.find(&key, &digest, self.now()).await? {
            if let Some(at) = taken_over {
                self.take_over(table.clone(), session, key, digest, (kept, at));
            }
            return Ok(Some(match kept {
                Kept::Nothing => Known::Missing(Missing::NotFound),
                Kept::At {
                    latitude,
                    longitude,
                    precise,
                } => Known::At {
                    latitude,
                    longitude,
                    precise,
                },
            }));
        }
        if !read.coming {
            return Ok(None);
        }
        let mut state = locked(&self.0.state);
        let now = Instant::now();
        let held = state
            .failed
            .get(&digest)
            .is_some_and(|failure| failure.until > now)
            || state.held.is_some_and(|until| until > now);
        if !state.front || held {
            return missing(Missing::Waiting);
        }
        let known = state.current.as_ref() == Some(&digest)
            || state.waiting.iter().any(|waiting| waiting.digest == digest);
        if !known && state.waiting.len() < MAX_WAITING {
            state.waiting.push_back(Waiting { key, digest });
        }
        missing(Missing::Looking)
    }

    /// Keeps the answer for another record's same address for this one too,
    /// beside whoever reads it: the write may have to wait. `session` is the
    /// one it was read in.
    fn take_over(
        &self,
        table: Table,
        session: u64,
        key: Key,
        digest: String,
        (kept, at): (Kept, DateTime<Utc>),
    ) {
        let service = self.clone();
        tokio::spawn(async move {
            let write = async {
                let _reading = service.0.gate.read().await;
                let _ordered = service.0.order.lock().await;
                // A closed workspace's file is not opened again for this.
                if locked(&service.0.state).session != session {
                    return;
                }
                if let Err(error) = table.keep(&key, &digest, &kept, at).await {
                    tracing::debug!(%error, "a known position was not kept for another record");
                }
                service.ask_sweep();
            };
            service.while_open(write).await;
        });
    }

    /// Goes through what waits, unless something already does.
    fn work(&self, source: Arc<dyn PositionSource>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        {
            let mut state = locked(&self.0.state);
            if state.working || state.waiting.is_empty() {
                return;
            }
            state.working = true;
        }
        let service = self.clone();
        runtime.spawn(async move {
            loop {
                let (waiting, session) = {
                    let mut state = locked(&service.0.state);
                    if !state.front {
                        state.waiting.clear();
                    }
                    let Some(waiting) = state.waiting.pop_front() else {
                        state.working = false;
                        return;
                    };
                    state.current = Some(waiting.digest.clone());
                    (waiting, state.session)
                };
                let next = service.look(&source, &waiting, session).await;
                {
                    let mut state = locked(&service.0.state);
                    state.current = None;
                    match next {
                        Next::Told => {}
                        Next::Again if state.session == session => {
                            state.waiting.push_front(waiting);
                        }
                        Next::Again => {}
                        Next::Stop => state.waiting.clear(),
                    }
                }
                let wait = match next {
                    Next::Again => TOO_FAST,
                    Next::Told | Next::Stop => {
                        service.changed();
                        source.pause()
                    }
                };
                tokio::time::sleep(wait).await;
            }
        });
    }

    /// The address waiting at `key`, if it may still be looked up as it was
    /// asked: the same session, a yes, and the same address of the same
    /// record, coming and without coordinates.
    async fn still(
        &self,
        source: &Arc<dyn PositionSource>,
        waiting: &Waiting,
        session: u64,
    ) -> Option<(Table, Value, String)> {
        let (engine, table) = {
            let state = locked(&self.0.state);
            if state.session != session {
                return None;
            }
            (state.engine.clone()?, state.table.clone()?)
        };
        if setting(&engine, source.platform()).await.ok()? != Some(true) {
            return None;
        }
        let read = self.read(&engine, &waiting.key).await.ok()??;
        if !read.coming || read.at().is_some() {
            return None;
        }
        let text = found::looked_up(&read.address)?;
        (digest(table.workspace(), &text) == waiting.digest).then_some((table, read.address, text))
    }

    async fn look(
        &self,
        source: &Arc<dyn PositionSource>,
        waiting: &Waiting,
        session: u64,
    ) -> Next {
        let text = {
            let _reading = self.0.gate.read().await;
            match self.still(source, waiting, session).await {
                Some((table, _, text)) => {
                    // Asked for just before the answer to the same address
                    // was written: it is not sent twice.
                    let known = table.find(&waiting.key, &waiting.digest, self.now()).await;
                    if matches!(known, Ok(Some(_))) {
                        return Next::Told;
                    }
                    text
                }
                None => return Next::Told,
            }
        };
        if !locked(&self.0.state).front {
            return Next::Stop;
        }
        let answer = source.find(&text).await;
        let found = match answer {
            Ok(found) => found,
            Err(NotLookedUp::TooFast) => return Next::Again,
            Err(NotLookedUp::Off) => {
                self.failed(&waiting.digest, session);
                return Next::Stop;
            }
            Err(NotLookedUp::DailyLimit) => {
                self.hold(self.timing().limited, session);
                return Next::Stop;
            }
            Err(NotLookedUp::Unreachable) => {
                let retry = self.timing().retry;
                let times = {
                    let mut state = locked(&self.0.state);
                    state.unreached += 1;
                    state.unreached
                };
                self.hold(retry[times.min(retry.len()) - 1], session);
                return Next::Stop;
            }
            Err(NotLookedUp::Failed) => {
                self.failed(&waiting.digest, session);
                return Next::Told;
            }
        };
        locked(&self.0.state).unreached = 0;
        self.while_open(self.answered(source, waiting, session, found))
            .await;
        Next::Told
    }

    /// Keeps what the maps answered, if it may still be.
    async fn answered(
        &self,
        source: &Arc<dyn PositionSource>,
        waiting: &Waiting,
        session: u64,
        found: Option<Found>,
    ) {
        let _reading = self.0.gate.read().await;
        let _ordered = self.0.order.lock().await;
        let Some((table, address, _)) = self.still(source, waiting, session).await else {
            return;
        };
        let place = found.and_then(|found| {
            found::judge(&address, &found).map(|precise| Kept::At {
                latitude: found.latitude,
                longitude: found.longitude,
                precise,
            })
        });
        let kept = place.unwrap_or(Kept::Nothing);
        if let Err(error) = table
            .keep(&waiting.key, &waiting.digest, &kept, self.now())
            .await
        {
            tracing::warn!(%error, "a looked-up position was not kept");
            self.failed(&waiting.digest, session);
            return;
        }
        locked(&self.0.state).failed.remove(&waiting.digest);
        // What went through the table meanwhile may have missed this one.
        self.ask_sweep();
    }

    /// Looks nothing up for `wait`, whatever the address.
    fn hold(&self, wait: Duration, session: u64) {
        {
            let mut state = locked(&self.0.state);
            // Nobody would tell another workspace when it ends.
            if state.session != session {
                return;
            }
            state.held = Some(Instant::now() + wait);
        }
        self.tell_after(wait, session);
    }

    fn failed(&self, digest: &str, session: u64) {
        let retry = self.timing().retry;
        let wait = {
            let mut state = locked(&self.0.state);
            if state.session != session {
                return;
            }
            let times = state.failed.get(digest).map_or(0, |failure| failure.times);
            let wait = retry[times.min(retry.len() - 1)];
            state.failed.insert(
                digest.to_owned(),
                Failure {
                    times: times + 1,
                    until: Instant::now() + wait,
                },
            );
            wait
        };
        self.tell_after(wait, session);
    }

    /// Has what waits asked for again after `wait`.
    fn tell_after(&self, wait: Duration, session: u64) {
        let service = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let Some(service) = service.upgrade().map(Self) else {
                return;
            };
            let on = {
                let state = locked(&service.0.state);
                state.session == session && state.front
            };
            if on {
                service.changed();
            }
        });
    }

    /// Something in the workspace may have changed: what is kept is gone
    /// through soon, once for a burst of changes.
    pub fn ask_sweep(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.source().is_none() || self.0.sweeping.swap(true, Ordering::SeqCst) {
            return;
        }
        let service = self.clone();
        let settle = self.timing().settle;
        runtime.spawn(async move {
            tokio::time::sleep(settle).await;
            service.0.sweeping.store(false, Ordering::SeqCst);
            service.sweep().await;
        });
    }

    /// Deletes every position that may no longer be kept. What is out of
    /// date goes first, whatever can or cannot be read of the workspace.
    pub async fn sweep(&self) {
        self.while_open(self.sweep_now()).await;
    }

    async fn sweep_now(&self) {
        let _reading = self.0.gate.read().await;
        let _ordered = self.0.order.lock().await;
        let (engine, table) = {
            let state = locked(&self.0.state);
            match (&state.engine, &state.table) {
                (Some(engine), Some(table)) => (engine.clone(), table.clone()),
                _ => return,
            }
        };
        if let Err(error) = self.gone_through(&engine, &table).await {
            tracing::debug!(%error, "looked-up positions were not gone through");
        }
    }

    /// How many answers are kept in the open workspace's file, for tests.
    #[doc(hidden)]
    pub async fn kept(&self) -> Option<usize> {
        let table = locked(&self.0.state).table.clone()?;
        table.rows().await.ok().map(|rows| rows.len())
    }

    /// The keys of the addresses answers are kept under, in order, for tests.
    #[doc(hidden)]
    pub async fn kept_under(&self) -> Option<Vec<String>> {
        let table = locked(&self.0.state).table.clone()?;
        let rows = table.rows().await.ok()?;
        let mut paths: Vec<String> = rows.iter().map(|row| row.key.path.key()).collect();
        paths.sort();
        Some(paths)
    }

    async fn gone_through(
        &self,
        engine: &ObjectService,
        table: &Table,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let rows = table.rows().await?;
        if rows.is_empty() {
            return Ok(());
        }
        table.expire(self.now()).await?;
        let on = match self.source() {
            Some(source) => setting(engine, source.platform()).await? == Some(true),
            None => false,
        };
        if !on {
            table.clear().await?;
            return Ok(());
        }
        for row in table.rows().await? {
            let read = self.read(engine, &row.key).await?;
            let stays = read.is_some_and(|read| {
                (read.coming || read.finished_of_today)
                    && read.at().is_none()
                    && found::looked_up(&read.address)
                        .is_some_and(|text| digest(table.workspace(), &text) == row.digest)
            });
            if !stays {
                table.remove(&row.key).await?;
            }
        }
        Ok(())
    }
}

/// The carried plugins' manifests, which say when a record is and whether
/// it is finished.
fn manifests() -> &'static [plugin_contract::Manifest] {
    static CARRIED: std::sync::OnceLock<Vec<plugin_contract::Manifest>> =
        std::sync::OnceLock::new();
    CARRIED.get_or_init(crate::plugins::bundled_manifests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_is_not_written_where_it_is_logged() {
        let kept = Kept::At {
            latitude: 38.71,
            longitude: -9.14,
            precise: true,
        };
        let known = Known::At {
            latitude: 38.71,
            longitude: -9.14,
            precise: true,
        };
        for text in [format!("{kept:?}"), format!("{known:?}")] {
            assert!(text.contains("precise: true"), "{text}");
            assert!(!text.contains("38") && !text.contains("9.14"), "{text}");
        }
        assert_eq!(format!("{:?}", Kept::Nothing), "Nothing");
    }

    /// A workspace closed between reading a known position and writing it
    /// for another record gets nothing back.
    #[tokio::test]
    async fn what_was_read_before_a_close_is_not_written_after_it() {
        let directory = tempfile::tempdir().expect("directory");
        let files = SqliteTenantDatabases::new(directory.path(), &store::file_migrations());
        let files = Arc::new(files);
        let workspace = Uuid::now_v7();
        let service = PositionService::default();
        let table = Table::new(workspace, files.clone());
        let write = |session, record: &str| {
            let key = Key {
                object: "example.work:visit".into(),
                record: record.into(),
                path: AddressPath::own("example.work:address"),
            };
            let known = (Kept::Nothing, Utc::now());
            service.take_over(table.clone(), session, key, "d".into(), known);
        };
        let before = locked(&service.0.state).session;
        service.forget().await;
        write(before, "read before");
        // Writes go one after another, so once this one is there the other
        // has had its turn.
        write(locked(&service.0.state).session, "read since");
        let mut rows = Vec::new();
        for _ in 0..500 {
            rows = table.rows().await.expect("read");
            if rows.iter().any(|row| row.key.record == "read since") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let records: Vec<&str> = rows.iter().map(|row| row.key.record.as_str()).collect();
        assert_eq!(records, ["read since"]);
    }
}
