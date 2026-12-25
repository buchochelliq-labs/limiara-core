//! Records on a map (ADR 0041 §10): while a page of the app lists some
//! records and asks for it, the phone draws them on its own map, in a
//! rectangle the page leaves free. Nothing here writes a record or reaches
//! a network.
//!
//! The shell's side is this service. The page says **which** records, by
//! object, address field and id, in the order they are numbered, and how
//! each looks; the service reads **their names and where they are**
//! through the engine as the member
//! ([`ObjectService::record_places`]), so sharing, field-level security
//! and the offline lease decide what is drawn, not the page. A native
//! plugin holding `device.map` ([`crate::capabilities`]) draws it.
//!
//! - **What is handed over** ([`Drawing`]) is only what is drawn: a number,
//!   a label for VoiceOver, a look and coordinates for each pin, and the
//!   rectangle. No record id, no object, no address text.
//! - **A record is never guessed at.** One whose address the member cannot
//!   read, or that holds no coordinates, has no pin; the page is told
//!   which have one ([`Answer::placed`]).
//! - **Nothing outlives what allowed it.** The map goes at once when the
//!   workspace closes, the member signs out, the device is wiped or another
//!   workspace opens. It is read again whenever records, plugins or the
//!   lease may have changed, and a read that fails, for whatever reason,
//!   draws nothing. A read that began before a close publishes nothing.
//! - **The member's own position is not here.** The native map shows it,
//!   and neither this service nor the page is ever told it.
//!
//! The page hears back by asking ([`MapService::next`]): which records are
//! on the map, that a pin was tapped, and that the picture is missing.

use platform_objects::record_places::RecordPlace;
use platform_objects::{ObjectError, ObjectService};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The most records one map draws: more than a day holds, and a bound on
/// what one request reads and hands to the phone.
pub const MAX_PINS: usize = 50;
/// The most characters of what the page says of a pin beside its name.
pub const MAX_DETAIL: usize = 120;
/// The most characters of a record's name in a pin's label.
const MAX_NAME: usize = 120;
/// The most characters of an object's, a field's or a record's id.
const MAX_ID: usize = 200;
/// The furthest a rectangle's edges may be from the page's corner.
const MAX_EDGE: f64 = 20_000.0;
/// The stable code of an engine refused because its offline lease ran out.
const LEASE_EXPIRED: &str = "sync.lease_expired";
/// How long after a change what is drawn is read again, once for a burst.
const SETTLE: Duration = Duration::from_millis(300);
/// How long after a read that failed it is tried again.
const RETRY: Duration = Duration::from_secs(5);

/// How many ticks in a row a page may leave without asking what changed
/// ([`MapService::next`]) before its map ends.
pub const SILENT_TICKS: u32 = 15;

/// How long one such tick is. Ticks are counted, not time, so a page does
/// not lose its map because iOS stopped the whole app for a while.
const TICK: Duration = Duration::from_secs(1);
/// How many of the last pages that left are remembered, so a request of
/// theirs that arrives late draws nothing.
const LEFT: usize = 32;

/// How a pin looks. What it stands for is the page's to say in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinLook {
    /// The one to go to: solid.
    Next,
    /// Finished: grey, with a tick.
    Finished,
    /// Ended without being finished: grey, with a dash.
    Stopped,
    /// Any other: outlined.
    Other,
}

/// One record the page asks to draw.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskedPin {
    /// Its public id.
    pub record: String,
    pub look: PinLook,
    /// What the page says of it beside its name, in the member's language,
    /// such as its time and state. VoiceOver reads it.
    #[serde(default)]
    pub detail: String,
}

/// What the page asks to draw: records of one object, in the order they
/// are numbered from 1.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapRequest {
    /// A word the page made up for this showing of a map. Records asked for
    /// with the word of the map still shown take the place of that map's: it
    /// keeps its place and what part of the world it shows. It ends with
    /// [`MapService::hide`], also before the page knows the map's number,
    /// and is never drawn again after it.
    pub page: String,
    pub object: String,
    /// The object's address field, by API name.
    pub address: String,
    pub pins: Vec<AskedPin>,
}

/// The rectangle the page leaves free, in its own points from its top left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// How the page shows the map now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapView {
    pub frame: Frame,
    /// Whether anything of the page is over the rectangle: the map lies
    /// above the page, so it is hidden meanwhile.
    #[serde(default)]
    pub covered: bool,
    /// The record the page shows the details of, by public id: its pin, by
    /// whatever number it is drawn with, is drawn larger.
    #[serde(default)]
    pub selected: Option<String>,
}

/// Why the map does not do what the page asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MapError {
    #[error("no workspace is open")]
    NoWorkspace,
    #[error("the request is not one a map can draw")]
    Invalid,
    /// The page left, the workspace closed, or another page's map replaced
    /// this one.
    #[error("the map is no longer shown")]
    Gone,
}

impl MapError {
    /// The stable error code.
    pub fn code(self) -> &'static str {
        match self {
            Self::NoWorkspace => "device.map_no_workspace",
            Self::Invalid => "device.map_invalid",
            Self::Gone => "device.map_gone",
        }
    }
}

/// One pin as the phone draws it.
#[derive(Clone, PartialEq, Serialize)]
pub struct Pin {
    pub number: u32,
    /// What VoiceOver reads: the number, the name and the page's detail.
    pub label: String,
    pub look: PinLook,
    pub latitude: f64,
    pub longitude: f64,
    /// How many pins before it are at the same place, so it is drawn
    /// beside them and not over them.
    pub beside: u32,
}

/// Says neither what nor where, wherever it is logged.
impl fmt::Debug for Pin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pin")
            .field("number", &self.number)
            .field("look", &self.look)
            .finish_non_exhaustive()
    }
}

/// What the phone draws: everything of it, each time it changes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drawing {
    /// Which map this is. A new one starts by showing all its pins.
    pub map: u64,
    /// Changes with the pins; a tap names it, so one on a pin that was
    /// since given another number is not taken for that one.
    pub revision: u64,
    pub pins: Vec<Pin>,
    pub frame: Frame,
    /// Whether something of the page is over the rectangle.
    pub covered: bool,
    /// The number of the pin drawn larger.
    pub selected: Option<u32>,
}

/// Why it is not known which records have a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unread {
    /// They are being read again.
    Loading,
    /// The workspace is locked until it next syncs.
    Locked,
    /// The member can no longer see them, or their object is gone.
    NotAvailable,
    /// The read failed; it is tried again.
    Failed,
}

/// What the page is told of its map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Answer {
    pub map: u64,
    /// Counts the changes; the page asks for those after it.
    pub change: u64,
    /// Counts the times the records may have changed since the map was first
    /// shown: with a higher one, the page reads its own list again.
    pub read: u64,
    /// Why it is not known which records have a pin; `None` when it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread: Option<Unread>,
    /// The records with a pin now, by public id; empty while not known.
    pub placed: Vec<String>,
    /// The records read and found without a map position. One in neither is
    /// not read yet.
    pub unplaced: Vec<String>,
    /// Whether the phone could not load the picture under the pins.
    pub picture_missing: bool,
    /// The record whose pin was tapped, once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tapped: Option<String>,
    /// The member is no longer shown where they are although nobody hid
    /// them, and why; once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<PositionEnd>,
}

/// Why the phone stopped showing the member where they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PositionEnd {
    /// The app may ask again.
    Off,
    /// The member took the permission away.
    Denied,
}

/// A page's session, from its first request until the page leaves, the
/// workspace closes or the page falls silent. It stays open with nothing to
/// draw and after a read that failed, so the page always hears what changes.
struct Open {
    id: u64,
    request: MapRequest,
    /// Counts what makes a read under way out of date: other records asked
    /// for, or the member or the plugins changed. `settled` is the one the
    /// pins were read for.
    version: u64,
    settled: u64,
    view: MapView,
    /// The page's number of that view.
    turn: u64,
    /// The pins of the last read, with the record each is for, and the
    /// records it found without a position.
    pins: Vec<(String, Pin)>,
    unplaced: Vec<String>,
    revision: u64,
    /// Why the pins are not what the member may see now; `None` when they
    /// are.
    unread: Option<Unread>,
    /// Counts what the page is told to read its own list again for.
    read: u64,
    /// The last of [`State::asks`] it was told of.
    told: u64,
    /// How many requests for the next change wait now, and for how many
    /// ticks in a row there was none.
    waiting: u32,
    silent: u32,
    picture_missing: bool,
    tapped: Option<String>,
    position: Option<PositionEnd>,
    change: u64,
}

impl Open {
    fn new(id: u64, request: MapRequest, asks: u64) -> Self {
        Self {
            id,
            request,
            version: 1,
            settled: 0,
            view: MapView::default(),
            turn: 0,
            pins: Vec::new(),
            unplaced: Vec::new(),
            revision: 0,
            unread: Some(Unread::Loading),
            read: 0,
            told: asks,
            waiting: 0,
            silent: 0,
            picture_missing: false,
            tapped: None,
            position: None,
            change: 1,
        }
    }

    /// What the page is told now; what is told once is not told again.
    fn answer(&mut self) -> Answer {
        let known = self.unread.is_none();
        let placed = self.pins.iter().map(|(record, _)| record.clone());
        Answer {
            map: self.id,
            change: self.change,
            read: self.read,
            unread: self.unread,
            placed: placed.filter(|_| known).collect(),
            unplaced: self.unplaced.clone(),
            picture_missing: self.picture_missing,
            tapped: self.tapped.take(),
            position: self.position.take(),
        }
    }

    /// The member or the plugins changed: what is drawn goes until it has
    /// been read again.
    fn outdate(&mut self) {
        self.version += 1;
        self.unread = Some(Unread::Loading);
        self.unplaced.clear();
        self.change += 1;
    }

    /// Takes what was read for the version `version`, when `asks` changes
    /// were asked for. `again` when nobody waits for this read, so the page
    /// must be told what it means for its own list.
    fn take(&mut self, read: Read, version: u64, asks: u64, again: bool) {
        let (pins, unplaced, unread) = match read {
            Ok((pins, unplaced)) => (pins, unplaced, None),
            Err(why) => (Vec::new(), Vec::new(), Some(why)),
        };
        let same_request = self.settled == version;
        let moved = self.pins != pins;
        let differs = moved || self.unplaced != unplaced || self.unread != unread;
        // What the pins do not show, such as another time or client, is on
        // the page's own list: it is told of every change once this settled,
        // and that its list is no longer the member's to see. A read that
        // failed settles nothing.
        let refused = unread.is_some() && self.unread != unread;
        let tells = unread != Some(Unread::Failed)
            && (refused || again && (self.told != asks || same_request && differs));
        if again && tells {
            self.told = asks;
        }
        if moved {
            self.revision += 1;
            self.tapped = None;
        }
        self.settled = version;
        self.pins = pins;
        self.unplaced = unplaced;
        self.unread = unread;
        self.read += u64::from(tells);
        self.change += u64::from(tells || differs);
    }
}

/// The pins of the records with a position and the ids of those without,
/// or why neither is known.
type Read = Result<(Vec<(String, Pin)>, Vec<String>), Unread>;

#[derive(Default)]
struct State {
    /// The open workspace's engine, acting as its member.
    engine: Option<ObjectService>,
    open: Option<Open>,
    /// The id the last session was given. Never reused, so a late word about
    /// one map is never taken for another's.
    last: u64,
    /// Counts what may have changed a record, with or without a session.
    asks: u64,
    /// When what is drawn is next read again, and the number of that wait:
    /// a sooner one takes its place.
    pending: Option<(tokio::time::Instant, u64)>,
    waits: u64,
    /// The words of the last sessions that ended.
    left: VecDeque<String>,
    /// The app is not in front: iOS may run it while the page's own code
    /// stands still.
    behind: bool,
}

impl State {
    /// The word `page` opens nothing from now on.
    fn leave(&mut self, page: &str) {
        if self.left.iter().any(|left| left == page) {
            return;
        }
        if self.left.len() >= LEFT {
            self.left.pop_front();
        }
        self.left.push_back(page.to_owned());
    }

    /// Ends the session that is open, whichever it is.
    fn end(&mut self) {
        if let Some(open) = self.open.take() {
            self.leave(&open.request.page);
        }
    }
}

/// What a read calls once it has read and before it publishes.
type ReadHook = Arc<dyn Fn() -> bool + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    drawing: tokio::sync::watch::Sender<Option<Drawing>>,
    /// Told on every change the page may be waiting for.
    changes: tokio::sync::Notify,
    /// Reads of the engine hold it; closing a workspace waits for them, so
    /// none touches the workspace's files after they are closed or deleted.
    gate: tokio::sync::RwLock<()>,
    /// One read at a time, from its start to what it publishes.
    order: tokio::sync::Mutex<()>,
    tick: Duration,
    hook: Option<ReadHook>,
}

/// The shell's map service: one for the app's lifetime.
#[derive(Clone)]
pub struct MapService(Arc<Inner>);

impl fmt::Debug for MapService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("MapService")
    }
}

impl Default for MapService {
    fn default() -> Self {
        Self::build(None, TICK)
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl MapService {
    fn build(hook: Option<ReadHook>, tick: Duration) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            drawing: tokio::sync::watch::channel(None).0,
            changes: tokio::sync::Notify::new(),
            gate: tokio::sync::RwLock::new(()),
            order: tokio::sync::Mutex::new(()),
            tick,
            hook,
        }))
    }

    /// A service whose reads call `hook` once they have read and before
    /// they publish, for tests of slow ones.
    pub fn with_read_hook(hook: impl Fn() + Send + Sync + 'static) -> Self {
        Self::with_reads(move || {
            hook();
            true
        })
    }

    /// As [`Self::with_read_hook`], where a read fails whenever `hook` says
    /// `false`.
    pub fn with_reads(hook: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::build(Some(Arc::new(hook)), TICK)
    }

    /// A service that gives up on a page [`SILENT_TICKS`] times `tick` after
    /// it stopped asking, for tests.
    pub fn with_tick(tick: Duration) -> Self {
        Self::build(None, tick)
    }

    /// [`Self::with_reads`] and [`Self::with_tick`] in one, for tests.
    pub fn with_tick_and_reads(
        tick: Duration,
        hook: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::build(Some(Arc::new(hook)), tick)
    }

    /// What the native plugin holds of it.
    pub fn handle(&self) -> MapHandle {
        MapHandle::new(self.clone())
    }

    /// Whether a workspace is open whose records a map could show.
    pub fn is_open(&self) -> bool {
        locked(&self.0.state).engine.is_some()
    }

    /// What the phone draws now: `None` for no map at all.
    pub fn drawing(&self) -> Option<Drawing> {
        self.0.drawing.borrow().clone()
    }

    /// Makes what `state` holds what the phone draws. Always called with
    /// the state locked, so nothing made from it is drawn after a later
    /// close. A map with no pin is not drawn.
    fn publish(&self, state: &State) {
        let drawing = state
            .open
            .as_ref()
            .filter(|open| open.unread.is_none() && !open.pins.is_empty())
            .map(|open| Drawing {
                map: open.id,
                pins: open.pins.iter().map(|(_, pin)| pin.clone()).collect(),
                revision: open.revision,
                frame: open.view.frame,
                covered: open.view.covered,
                selected: open.view.selected.as_ref().and_then(|selected| {
                    let pin = open.pins.iter().find(|(record, _)| record == selected);
                    pin.map(|(_, pin)| pin.number)
                }),
            });
        self.0.drawing.send_if_modified(|current| {
            let changed = *current != drawing;
            if changed {
                *current = drawing;
            }
            changed
        });
    }

    /// A workspace opened: `engine` reads it as its member. The open
    /// workspace also gets a new engine when its member's profile changes:
    /// what is drawn was read as the member they were, so it goes until it
    /// has been read as the member they are. Another member's or
    /// workspace's map ends.
    pub fn opened(&self, engine: ObjectService) {
        {
            let mut state = locked(&self.0.state);
            let same = state.engine.as_ref().map(whose) == Some(whose(&engine));
            state.engine = Some(engine);
            match &mut state.open {
                Some(open) if same => open.outdate(),
                _ => state.end(),
            }
            self.publish(&state);
        }
        self.0.changes.notify_waiters();
        self.ask();
    }

    /// No workspace is open from now on, whoever or whatever closed it:
    /// the phone draws nothing.
    pub fn closed(&self) {
        {
            let mut state = locked(&self.0.state);
            state.engine = None;
            state.end();
            self.publish(&state);
        }
        self.0.changes.notify_waiters();
    }

    /// Waits for the engine reads that began before [`Self::closed`]. The
    /// controller calls it before a workspace's files are closed or deleted.
    pub async fn drained(&self) {
        drop(self.0.gate.write().await);
    }

    /// Which plugins the workspace has changed: what is drawn goes until
    /// it has been read again.
    pub fn plugins_changed(&self) {
        {
            let mut state = locked(&self.0.state);
            let Some(open) = &mut state.open else {
                return;
            };
            open.outdate();
            self.publish(&state);
        }
        self.0.changes.notify_waiters();
        self.ask();
    }

    /// A record may have changed: asks for what is drawn to be read again
    /// soon, once for a burst of changes, and the page to be told. A map
    /// whose first read is under way is read again after it. Outside a
    /// runtime nothing is read.
    pub fn ask(&self) {
        locked(&self.0.state).asks += 1;
        self.ask_after(SETTLE);
    }

    /// As [`Self::ask`], when nothing says that a record changed: only the
    /// lease may have. The page is told if what is drawn did.
    pub fn check(&self) {
        self.ask_after(SETTLE);
    }

    /// Reads again after `wait`, or at the wait already begun if that one
    /// ends sooner.
    fn ask_after(&self, wait: Duration) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let at = tokio::time::Instant::now() + wait;
        let number = {
            let mut state = locked(&self.0.state);
            if state.open.is_none() || state.pending.is_some_and(|(sooner, _)| sooner <= at) {
                return;
            }
            state.waits += 1;
            state.pending = Some((at, state.waits));
            state.waits
        };
        let service = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep_until(at).await;
            {
                let mut state = locked(&service.0.state);
                if state.pending.map(|(_, number)| number) != Some(number) {
                    return;
                }
                state.pending = None;
            }
            service.refresh().await;
        });
    }

    /// Reads as the member what the open map draws. Whatever the reason a
    /// read fails, nothing is drawn until one succeeds.
    pub async fn refresh(&self) {
        let id = locked(&self.0.state).open.as_ref().map(|open| open.id);
        if let Some(id) = id {
            self.settle(id, true).await;
        }
    }

    /// Reads what the session `id` lists until the read is of what it lists
    /// and of who the member is by then, and publishes that. Unless `again`,
    /// one already read is not read twice.
    async fn settle(&self, id: u64, again: bool) {
        let _reading = self.0.gate.read().await;
        let _ordered = self.0.order.lock().await;
        let failed = loop {
            let (engine, request, version, asks) = {
                let state = locked(&self.0.state);
                let open = state.open.as_ref().filter(|open| open.id == id);
                let (Some(engine), Some(open)) = (&state.engine, open) else {
                    return;
                };
                if !again && open.settled == open.version {
                    return;
                }
                let request = open.request.clone();
                (engine.clone(), request, open.version, state.asks)
            };
            let read = self.read(&engine, &request).await;
            let mut state = locked(&self.0.state);
            let Some(open) = state.open.as_mut().filter(|open| open.id == id) else {
                return;
            };
            if open.version != version {
                continue;
            }
            open.take(read, version, asks, again);
            let failed = open.unread == Some(Unread::Failed);
            self.publish(&state);
            break failed;
        };
        self.0.changes.notify_waiters();
        if failed {
            self.ask_after(RETRY);
        }
    }

    async fn read(&self, engine: &ObjectService, request: &MapRequest) -> Read {
        // A workspace that lives on the phone only has no lease and never
        // locks.
        match engine.lease().await {
            Ok(lease) if lease.locked => return Err(Unread::Locked),
            Ok(_) | Err(ObjectError::PermissionDenied) => {}
            Err(error) => return Err(refused(&error)),
        }
        let ids: Vec<String> = request.pins.iter().map(|pin| pin.record.clone()).collect();
        let places = if ids.is_empty() {
            Vec::new()
        } else {
            engine
                .record_places(&request.object, &request.address, &ids)
                .await
                .map_err(|error| refused(&error))?
        };
        if self.0.hook.as_ref().is_some_and(|hook| !hook()) {
            return Err(Unread::Failed);
        }
        Ok(pins(request, &places))
    }

    /// Draws what the page asks for, once it says where ([`Self::view`]),
    /// and opens its session with the first request. Answers which records
    /// have a pin, or why that is not known; the session is open either way.
    pub async fn show(&self, request: MapRequest) -> Result<Answer, MapError> {
        sound(&request)?;
        let (id, fresh) = {
            let mut state = locked(&self.0.state);
            if state.engine.is_none() {
                return Err(MapError::NoWorkspace);
            }
            if state.left.contains(&request.page) {
                return Err(MapError::Gone);
            }
            match &mut state.open {
                // What was read before stays drawn, and is answered for the
                // records it was read for, until the new ones are read.
                Some(open) if open.request.page == request.page => {
                    open.request = request;
                    open.version += 1;
                    open.silent = 0;
                    open.tapped = None;
                    (open.id, false)
                }
                _ => {
                    state.end();
                    state.last += 1;
                    let id = state.last;
                    state.open = Some(Open::new(id, request, state.asks));
                    self.publish(&state);
                    (id, true)
                }
            }
        };
        if fresh {
            self.0.changes.notify_waiters();
            self.listen_for_page(id);
        }
        // The page waits for this answer: however long the read takes, it
        // is not silent.
        let _waiting = Waiting::on(self, id)?;
        self.settle(id, false).await;
        let mut state = locked(&self.0.state);
        let open = state.open.as_mut().filter(|open| open.id == id);
        let answer = open.map(Open::answer).ok_or(MapError::Gone);
        // Before the guard, which locks the state again.
        drop(state);
        answer
    }

    /// Ends the session `map` once its page stops asking what changed while
    /// the app is in front: a page that is gone may never have said so.
    fn listen_for_page(&self, map: u64) {
        let service = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(service.0.tick).await;
                {
                    let mut state = locked(&service.0.state);
                    let behind = state.behind;
                    let Some(open) = state.open.as_mut().filter(|open| open.id == map) else {
                        return;
                    };
                    open.silent = if behind || open.waiting > 0 {
                        0
                    } else {
                        open.silent + 1
                    };
                    if open.silent < SILENT_TICKS {
                        continue;
                    }
                }
                service.end(|open| open.id == map && open.waiting == 0);
            }
        });
    }

    /// Where the page leaves room for the map `map`, whether anything is
    /// over it, and which pin it shows the details of. Of two that crossed
    /// on the way, the one with the higher `turn` stays.
    pub fn view(&self, map: u64, turn: u64, view: MapView) -> Result<(), MapError> {
        let Frame {
            x,
            y,
            width,
            height,
        } = view.frame;
        let far = |edge: f64| !edge.is_finite() || edge.abs() > MAX_EDGE;
        if [x, y, width, height].into_iter().any(far) || width < 0.0 || height < 0.0 {
            return Err(MapError::Invalid);
        }
        let mut state = locked(&self.0.state);
        let open = state
            .open
            .as_mut()
            .filter(|open| open.id == map)
            .ok_or(MapError::Gone)?;
        if turn < open.turn {
            return Ok(());
        }
        open.turn = turn;
        open.view = view;
        self.publish(&state);
        Ok(())
    }

    /// The page no longer shows the map it asked for with the word `page`,
    /// drawn or still being read. It waits for no read.
    pub fn hide(&self, page: &str) {
        if page.chars().count() <= MAX_ID {
            locked(&self.0.state).leave(page);
        }
        self.end(|open| open.request.page == page);
    }

    /// The page itself was loaded again, or is gone: whatever it showed.
    pub fn page_loaded(&self) {
        self.end(|_| true);
    }

    fn end(&self, which: impl Fn(&Open) -> bool) {
        {
            let mut state = locked(&self.0.state);
            if !state.open.as_ref().is_some_and(which) {
                return;
            }
            state.end();
            self.publish(&state);
        }
        self.0.changes.notify_waiters();
    }

    /// Whether `map` is the one the page has open.
    pub fn is_shown(&self, map: u64) -> bool {
        locked(&self.0.state)
            .open
            .as_ref()
            .is_some_and(|open| open.id == map)
    }

    /// What changed of the map `map` since the change `after`, waiting up
    /// to `wait` for something to; `None` when nothing did.
    pub async fn next(
        &self,
        map: u64,
        after: u64,
        wait: Duration,
    ) -> Result<Option<Answer>, MapError> {
        let deadline = tokio::time::Instant::now() + wait;
        let _waiting = Waiting::on(self, map)?;
        loop {
            let notified = self.0.changes.notified();
            tokio::pin!(notified);
            // Listening before looking: a change between the two is heard.
            notified.as_mut().enable();
            {
                let mut state = locked(&self.0.state);
                let open = state
                    .open
                    .as_mut()
                    .filter(|open| open.id == map)
                    .ok_or(MapError::Gone)?;
                if open.change > after {
                    return Ok(Some(open.answer()));
                }
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Ok(None);
            }
        }
    }

    /// Changes the open map `map`, when it is still that one, and tells
    /// the page if `change` says it changed.
    fn heard(&self, map: u64, change: impl FnOnce(&mut Open) -> bool) {
        {
            let mut state = locked(&self.0.state);
            let Some(open) = state.open.as_mut().filter(|open| open.id == map) else {
                return;
            };
            if !change(open) {
                return;
            }
            open.change += 1;
        }
        self.0.changes.notify_waiters();
    }
}

/// A page waiting for the next change of a map, until it is dropped.
struct Waiting<'a> {
    service: &'a MapService,
    map: u64,
}

impl<'a> Waiting<'a> {
    fn on(service: &'a MapService, map: u64) -> Result<Self, MapError> {
        let mut state = locked(&service.0.state);
        let open = state
            .open
            .as_mut()
            .filter(|open| open.id == map)
            .ok_or(MapError::Gone)?;
        open.waiting += 1;
        open.silent = 0;
        Ok(Self { service, map })
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = locked(&self.service.0.state);
        if let Some(open) = state.open.as_mut().filter(|open| open.id == self.map) {
            open.waiting = open.waiting.saturating_sub(1);
        }
    }
}

/// The workspace and the member `engine` reads as.
fn whose(engine: &ObjectService) -> (uuid::Uuid, uuid::Uuid) {
    let caller = engine.caller();
    (caller.tenant_id(), caller.user_id())
}

fn refused(error: &ObjectError) -> Unread {
    match error {
        ObjectError::Conflict(LEASE_EXPIRED) => Unread::Locked,
        ObjectError::NotFound | ObjectError::PermissionDenied | ObjectError::Validation(_) => {
            Unread::NotAvailable
        }
        _ => Unread::Failed,
    }
}

/// Whether a map can draw `request`: records, or none, each once, not too
/// many, with short plain words.
fn sound(request: &MapRequest) -> Result<(), MapError> {
    let id = |text: &str| !text.is_empty() && text.chars().count() <= MAX_ID;
    let mut records = BTreeSet::new();
    let good = id(&request.page)
        && id(&request.object)
        && id(&request.address)
        && request.pins.len() <= MAX_PINS
        && request.pins.iter().all(|pin| {
            id(&pin.record)
                && records.insert(&pin.record)
                && pin.detail.chars().count() <= MAX_DETAIL
                && !pin.detail.chars().any(char::is_control)
        });
    good.then_some(()).ok_or(MapError::Invalid)
}

/// The pins of `request`'s records that `places` places, numbered by their
/// place in the request, so a record without one keeps its number; and the
/// ids of those read without one. A record that was not read is in neither.
fn pins(request: &MapRequest, places: &[RecordPlace]) -> (Vec<(String, Pin)>, Vec<String>) {
    let mut unplaced = Vec::new();
    let mut pins: Vec<(String, Pin)> = Vec::new();
    for (number, asked) in (1u32..).zip(&request.pins) {
        let Some(place) = places.iter().find(|place| place.record == asked.record) else {
            continue;
        };
        let name = &place.name;
        let Some((latitude, longitude)) = place.at else {
            unplaced.push(asked.record.clone());
            continue;
        };
        // Some ten metres: closer than two pins can be told apart.
        let near = |other: &Pin| {
            (other.latitude - latitude).abs() < 1e-4 && (other.longitude - longitude).abs() < 1e-4
        };
        let beside = pins.iter().filter(|(_, other)| near(other)).count();
        let name: String = name
            .chars()
            .filter(|character| !character.is_control())
            .take(MAX_NAME)
            .collect();
        let number_text = number.to_string();
        let label = [number_text.as_str(), name.trim(), asked.detail.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        pins.push((
            asked.record.clone(),
            Pin {
                number,
                label,
                look: asked.look,
                latitude,
                longitude,
                beside: u32::try_from(beside).unwrap_or_default(),
            },
        ));
    }
    (pins, unplaced)
}

/// What a native plugin holding `device.map` reaches: what to draw, and a
/// way to say a pin was tapped or the picture is missing. It learns no
/// record's id and reads nothing.
#[derive(Debug)]
pub struct MapHandle {
    service: MapService,
    drawing: tokio::sync::watch::Receiver<Option<Drawing>>,
}

/// The app is closing: what to draw has no more changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapsEnded;

impl MapHandle {
    pub(crate) fn new(service: MapService) -> Self {
        let mut drawing = service.0.drawing.subscribe();
        // What it is now is the plugin's first change.
        drawing.mark_changed();
        Self { service, drawing }
    }

    /// What to draw now, then each time it changes; `None` for no map.
    pub async fn changed(&mut self) -> Result<Option<Drawing>, MapsEnded> {
        self.drawing.changed().await.map_err(|_| MapsEnded)?;
        Ok(self.drawing.borrow_and_update().clone())
    }

    /// Whether the app is in front now. Behind, a silent page is not taken
    /// for one that is gone, and in front again its silence starts anew.
    pub fn active(&self, active: bool) {
        let mut state = locked(&self.service.0.state);
        state.behind = !active;
        if let Some(open) = &mut state.open {
            open.silent = 0;
        }
    }

    /// The phone stopped showing the member on the map `map`, without being
    /// asked to.
    pub fn position_ended(&self, map: u64, why: PositionEnd) {
        self.service.heard(map, |open| {
            open.position = Some(why);
            true
        });
    }

    /// The member tapped the pin `number` of the map `map`, drawn in its
    /// `revision`.
    pub fn tapped(&self, map: u64, revision: u64, number: u32) {
        self.service.heard(map, |open| {
            if open.revision != revision {
                return false;
            }
            let record = open
                .pins
                .iter()
                .find(|(_, pin)| pin.number == number)
                .map(|(record, _)| record.clone());
            let known = record.is_some();
            if known {
                open.tapped = record;
            }
            known
        });
    }

    /// Whether the picture under the pins of `map` could not be loaded.
    pub fn picture(&self, map: u64, missing: bool) {
        self.service.heard(map, |open| {
            std::mem::replace(&mut open.picture_missing, missing) != missing
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_objects::record_places::AddressPath;

    fn asked(record: &str, detail: &str) -> AskedPin {
        AskedPin {
            record: record.to_owned(),
            look: PinLook::Other,
            detail: detail.to_owned(),
        }
    }

    fn request(pins: Vec<AskedPin>) -> MapRequest {
        MapRequest {
            page: "page".to_owned(),
            object: "example.work:task".to_owned(),
            address: "example.work:place".to_owned(),
            pins,
        }
    }

    fn place(record: &str, name: &str, at: Option<(f64, f64)>) -> RecordPlace {
        RecordPlace {
            record: record.to_owned(),
            name: name.to_owned(),
            path: AddressPath::own("example.work:place"),
            at,
        }
    }

    #[test]
    fn a_record_without_a_place_keeps_its_number_and_has_no_pin() {
        let request = request(vec![
            asked("a", "09:00"),
            asked("b", ""),
            asked("c", " 11:00 "),
            asked("d", ""),
        ]);
        let places = [
            place("d", "Last\n one", Some((38.70001, -9.1))),
            place("a", "First", Some((38.7, -9.1))),
            place("b", "Second", None),
        ];
        let (drawn, unplaced) = pins(&request, &places);
        // "c" was not read: nothing is known of its position.
        assert_eq!(unplaced, ["b"]);
        let shown: Vec<_> = drawn
            .iter()
            .map(|(record, pin)| (record.as_str(), pin.number, pin.label.as_str(), pin.beside))
            .collect();
        assert_eq!(
            shown,
            [("a", 1, "1, First, 09:00", 0), ("d", 4, "4, Last one", 1)]
        );
        // A log of one says neither its label nor where it is.
        let logged = format!("{drawn:?}");
        assert!(!logged.contains("First") && !logged.contains("38.7"));
    }

    #[test]
    fn a_request_is_bounded_and_names_each_record_once() {
        let many = |count: usize| {
            request(
                (0..count)
                    .map(|index| asked(&index.to_string(), ""))
                    .collect(),
            )
        };
        assert_eq!(sound(&many(MAX_PINS)), Ok(()));
        assert_eq!(sound(&many(MAX_PINS + 1)), Err(MapError::Invalid));
        assert_eq!(sound(&many(0)), Ok(()));
        for pins in [
            vec![asked("a", ""), asked("a", "")],
            vec![asked("", "")],
            vec![asked("a", "one\ntwo")],
            vec![asked("a", &"x".repeat(MAX_DETAIL + 1))],
        ] {
            assert_eq!(sound(&request(pins)), Err(MapError::Invalid));
        }
    }
}
