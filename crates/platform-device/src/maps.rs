//! Records on a map (ADR 0041 §10): while a page of the app lists some
//! records and asks for it, the phone draws them on its own map, in a
//! rectangle the page leaves free. Nothing here writes a record.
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
//!   read has no pin; the page is told which have one
//!   ([`Answer::placed`]). One that holds no coordinates is where the
//!   device's own lookup of its address says ([`crate::positions`]), if it
//!   may look; the page is told which of those are approximate
//!   ([`Answer::approximate`]) and why the others have no pin
//!   ([`Answer::missing`]), never where any of them is.
//! - **Nothing outlives what allowed it.** The map goes at once when the
//!   workspace closes, the member signs out, the device is wiped or another
//!   workspace opens. It is read again whenever records, plugins or the
//!   lease may have changed, and a read that fails, for whatever reason,
//!   draws nothing. A read that began before a close publishes nothing.
//! - **The member's own position is not here.** The native map shows it,
//!   and neither this service nor the page is ever told it.
//! - **The way to a record** ([`MapService::route`]) is worked out by the
//!   phone's maps, from where the phone is to one pin. This service only
//!   says whether it may be asked for, and where the pin is: when somebody
//!   allowed saved addresses to be looked up and the member said yes to the
//!   phone sending where it is, to one record in each showing, and only so
//!   often.
//!
//! The page hears back by asking ([`MapService::next`]): which records are
//! on the map, that a pin was tapped, and that the picture is missing.

use crate::activity::{Destination, Way};
use crate::positions::{Known, Missing, PositionService, Wanted};
use platform_objects::record_places::RecordPlace;
use platform_objects::{ObjectError, ObjectService};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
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
/// How many ways one showing of a map asks the phone for, all to the same
/// record: one when the page opens, and what the member or a phone back
/// online asks for.
pub const MAX_ROUTES: u32 = 6;
/// How many ways the phone is asked for within [`ROUTES_WITHIN`], whatever
/// is shown: how far it is from many places says where it is.
pub const MAX_ROUTES_WITHIN: usize = 20;
/// The time [`MAX_ROUTES_WITHIN`] counts over.
pub const ROUTES_WITHIN: Duration = Duration::from_secs(60 * 60);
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
    /// How the page says in the member's language that a pin is only near
    /// its address. VoiceOver reads it with such a pin.
    #[serde(default)]
    pub approximate: String,
    /// Addresses that could not be looked up are tried again now: the member
    /// asked, or the phone is back online.
    #[serde(default)]
    pub retry: bool,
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
    /// Nobody allowed saved addresses to be looked up, or somebody turned
    /// it off: nothing of a record is sent to the maps.
    #[error("address lookup is not allowed")]
    LookupOff,
    /// The record has no pin to go to.
    #[error("the record is not on the map")]
    NoPin,
    /// The member did not say yes to the phone sending where it is.
    #[error("the member has not allowed ways from where they are")]
    WaysNotAllowed,
    /// The map already shows the way to another record.
    #[error("this map shows the way to another record")]
    OtherRoute,
    #[error("too many ways were asked for")]
    TooManyRoutes,
    #[error("the choice could not be saved")]
    NotSaved,
}

impl MapError {
    /// The stable error code.
    pub fn code(self) -> &'static str {
        match self {
            Self::NoWorkspace => "device.map_no_workspace",
            Self::Invalid => "device.map_invalid",
            Self::Gone => "device.map_gone",
            Self::LookupOff => "device.map_lookup_off",
            Self::NoPin => "device.map_no_pin",
            Self::WaysNotAllowed => "device.map_ways_not_allowed",
            Self::OtherRoute => "device.map_other_route",
            Self::TooManyRoutes => "device.map_too_many_routes",
            Self::NotSaved => "device.map_not_saved",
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

/// Where the phone is asked the way to. Where it starts is not here: only
/// the phone's maps know that.
#[derive(Clone, Copy, PartialEq)]
pub struct RouteTo {
    pub map: u64,
    pub latitude: f64,
    pub longitude: f64,
}

/// Says not where, wherever it is logged.
impl fmt::Debug for RouteTo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RouteTo")
            .field("map", &self.map)
            .finish_non_exhaustive()
    }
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
    /// Those of `placed` that are only near their address, such as on its
    /// street.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub approximate: Vec<String>,
    /// Why those of `unplaced` have no position, where the device looks
    /// addresses up; one without a reason has no address to look up.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub missing: BTreeMap<String, Missing>,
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
    /// What the last read found.
    shown: Shown,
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
    /// The record ways were asked for to, and how many.
    routes: Option<(String, u32)>,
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
            shown: Shown::default(),
            revision: 0,
            unread: Some(Unread::Loading),
            read: 0,
            told: asks,
            waiting: 0,
            silent: 0,
            routes: None,
            picture_missing: false,
            tapped: None,
            position: None,
            change: 1,
        }
    }

    /// What the page is told now; what is told once is not told again.
    fn answer(&mut self) -> Answer {
        let known = self.unread.is_none();
        let placed = self.shown.pins.iter().map(|(record, _)| record.clone());
        let approximate = self.shown.approximate.iter().cloned();
        Answer {
            map: self.id,
            change: self.change,
            read: self.read,
            unread: self.unread,
            placed: placed.filter(|_| known).collect(),
            unplaced: self.shown.unplaced.clone(),
            approximate: approximate.filter(|_| known).collect(),
            missing: self.shown.missing.clone(),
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
        self.shown.unplaced.clear();
        self.shown.missing.clear();
        self.change += 1;
    }

    /// Takes what was read for the version `version`, when `asks` changes
    /// were asked for. `again` when nobody waits for this read, so the page
    /// must be told what it means for its own list.
    fn take(&mut self, read: Read, version: u64, asks: u64, again: bool) {
        let (shown, unread) = match read {
            Ok(shown) => (shown, None),
            Err(why) => (Shown::default(), Some(why)),
        };
        let same_request = self.settled == version;
        let moved = self.shown.pins != shown.pins;
        let differs = self.shown != shown || self.unread != unread;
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
        self.shown = shown;
        self.unread = unread;
        self.read += u64::from(tells);
        self.change += u64::from(tells || differs);
    }
}

/// What a read found of the records asked for.
#[derive(Debug, Default, PartialEq)]
struct Shown {
    /// The pins, with the record each is for.
    pins: Vec<(String, Pin)>,
    /// The records of the pins that are only near their address.
    approximate: Vec<String>,
    /// The records without a position, and why, where that is known.
    unplaced: Vec<String>,
    missing: BTreeMap<String, Missing>,
    /// The address of each record with a pin, as it was before the pin's
    /// place was read.
    addresses: BTreeMap<String, Destination>,
}

/// What was found, or why it is not known.
type Read = Result<Shown, Unread>;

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
    /// The member said yes to the phone sending where it is, for a way.
    ways_allowed: bool,
    /// The ways asked for of late, whatever was shown or open.
    recent: Recent,
}

/// When the last ways were asked for.
#[derive(Default)]
struct Recent(VecDeque<tokio::time::Instant>);

impl Recent {
    /// Whether another may be asked for at `now`.
    fn has_room(&mut self, now: tokio::time::Instant) -> bool {
        while self
            .0
            .front()
            .is_some_and(|asked| now.duration_since(*asked) >= ROUTES_WITHIN)
        {
            self.0.pop_front();
        }
        self.0.len() < MAX_ROUTES_WITHIN
    }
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
    /// Where addresses without coordinates are.
    positions: std::sync::OnceLock<PositionService>,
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
            positions: std::sync::OnceLock::new(),
        }))
    }

    /// Asks `positions` where an address without coordinates is, and reads
    /// again when that changes.
    pub(crate) fn attach(&self, positions: &PositionService) {
        if self.0.positions.set(positions.clone()).is_ok() {
            let service = Arc::downgrade(&self.0);
            positions.listen(move || {
                if let Some(service) = service.upgrade() {
                    Self(service).check();
                }
            });
        }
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
            .filter(|open| open.unread.is_none() && !open.shown.pins.is_empty())
            .map(|open| Drawing {
                map: open.id,
                pins: open.shown.pins.iter().map(|(_, pin)| pin.clone()).collect(),
                revision: open.revision,
                frame: open.view.frame,
                covered: open.view.covered,
                selected: open.view.selected.as_ref().and_then(|selected| {
                    let pin = open
                        .shown
                        .pins
                        .iter()
                        .find(|(record, _)| record == selected);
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
        let found = self.looked_up(engine, request, &places).await;
        if self.0.hook.as_ref().is_some_and(|hook| !hook()) {
            return Err(Unread::Failed);
        }
        Ok(pins(request, &places, &found))
    }

    /// What the device's own lookup says of the records of `places` that hold
    /// no coordinates.
    async fn looked_up(
        &self,
        engine: &ObjectService,
        request: &MapRequest,
        places: &[RecordPlace],
    ) -> BTreeMap<String, Known> {
        let Some(positions) = self.0.positions.get() else {
            return BTreeMap::new();
        };
        let wanted: Vec<Wanted> = places
            .iter()
            .filter(|place| place.at.is_none())
            .map(|place| Wanted {
                object: request.object.clone(),
                record: place.record.clone(),
                path: place.path.clone(),
            })
            .collect();
        if wanted.is_empty() {
            return BTreeMap::new();
        }
        let known = positions.places(engine, &wanted).await;
        wanted
            .into_iter()
            .zip(known)
            .filter_map(|(wanted, known)| Some((wanted.record, known?)))
            .collect()
    }

    /// Draws what the page asks for, once it says where ([`Self::view`]),
    /// and opens its session with the first request. Answers which records
    /// have a pin, or why that is not known; the session is open either way.
    pub async fn show(&self, request: MapRequest) -> Result<Answer, MapError> {
        sound(&request)?;
        if let Some(positions) = self.0.positions.get().filter(|_| request.retry) {
            positions.retry();
        }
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

    /// Whether the member said yes to the phone sending where it is to its
    /// maps, for each way they ask for.
    pub fn ways_allowed(&self) -> bool {
        locked(&self.0.state).ways_allowed
    }

    /// What the member answered, as the controller keeps it for the
    /// workspace it opens and for them.
    pub(crate) fn set_ways_allowed(&self, allowed: bool) {
        locked(&self.0.state).ways_allowed = allowed;
    }

    /// Whether the way to `record` may be asked for now, as [`Self::route`]
    /// decides it: read before the member is asked for their position.
    pub async fn may_route(&self, map: u64, record: &str) -> Result<(), MapError> {
        self.way(map, record, false).await.map(|_| ())
    }

    /// Where the way to `record`, one of those on the map `map`, leads, when
    /// the phone may ask its maps for it: the member said yes to sending
    /// where they are, and somebody allowed saved addresses to be looked up
    /// for this workspace on this device. Both are read each time, also for
    /// a record that holds its own coordinates. One showing leads to one
    /// record, and only so many ways are asked for in an hour.
    pub async fn route(&self, map: u64, record: &str) -> Result<RouteTo, MapError> {
        self.way(map, record, true).await
    }

    async fn way(&self, map: u64, record: &str, asks: bool) -> Result<RouteTo, MapError> {
        let engine = {
            let state = locked(&self.0.state);
            let shown = state.open.as_ref().is_some_and(|open| open.id == map);
            let engine = state.engine.clone().filter(|_| shown);
            engine.ok_or(MapError::Gone)?
        };
        let allowed = {
            let _reading = self.0.gate.read().await;
            match self.0.positions.get() {
                Some(positions) => positions.allowed(&engine).await,
                None => false,
            }
        };
        // What the map shows by now, after the setting was read.
        let mut state = locked(&self.0.state);
        let State {
            open,
            recent,
            ways_allowed,
            ..
        } = &mut *state;
        let open = open
            .as_mut()
            .filter(|open| open.id == map)
            .ok_or(MapError::Gone)?;
        if !allowed {
            return Err(MapError::LookupOff);
        }
        if !*ways_allowed {
            return Err(MapError::WaysNotAllowed);
        }
        let known = open.unread.is_none();
        let to = open
            .shown
            .pins
            .iter()
            .find(|(placed, _)| known && placed == record)
            .map(|(_, pin)| RouteTo {
                map,
                latitude: pin.latitude,
                longitude: pin.longitude,
            })
            .ok_or(MapError::NoPin)?;
        let before = match &open.routes {
            Some((other, _)) if other != record => return Err(MapError::OtherRoute),
            Some((_, times)) => *times,
            None => 0,
        };
        let now = tokio::time::Instant::now();
        if before >= MAX_ROUTES || !recent.has_room(now) {
            return Err(MapError::TooManyRoutes);
        }
        if asks {
            open.routes = Some((record.to_owned(), before + 1));
            recent.0.push_back(now);
        }
        Ok(to)
    }

    /// The record `record` of the map `map`, with the object and the address
    /// its page asked for, and what that address held when its pin was read.
    /// Asked for before [`Self::route`], it is never newer than the pin the
    /// way leads to.
    pub fn leads(&self, map: u64, record: &str) -> Option<(Way, Destination)> {
        let state = locked(&self.0.state);
        let open = state.open.as_ref().filter(|open| open.id == map)?;
        let way = Way {
            object: open.request.object.clone(),
            address: open.request.address.clone(),
            record: record.to_owned(),
        };
        Some((way, open.shown.addresses.get(record)?.clone()))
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
        && request.approximate.chars().count() <= MAX_DETAIL
        && !request.approximate.chars().any(char::is_control)
        && request.pins.iter().all(|pin| {
            id(&pin.record)
                && records.insert(&pin.record)
                && pin.detail.chars().count() <= MAX_DETAIL
                && !pin.detail.chars().any(char::is_control)
        });
    good.then_some(()).ok_or(MapError::Invalid)
}

/// The pins of `request`'s records that `places` places, or `found` does for
/// one without coordinates, numbered by their place in the request, so a
/// record without a pin keeps its number; and those read without a position.
/// A record that was not read is in neither.
fn pins(request: &MapRequest, places: &[RecordPlace], found: &BTreeMap<String, Known>) -> Shown {
    let mut shown = Shown::default();
    let pins = &mut shown.pins;
    for (number, asked) in (1u32..).zip(&request.pins) {
        let Some(place) = places.iter().find(|place| place.record == asked.record) else {
            continue;
        };
        let name = &place.name;
        let (at, near) = match (place.at, found.get(&place.record)) {
            (Some(at), _) => (Some(at), false),
            (
                None,
                Some(Known::At {
                    latitude,
                    longitude,
                    precise,
                }),
            ) => (Some((*latitude, *longitude)), !precise),
            (None, Some(Known::Missing(why))) => {
                shown.missing.insert(asked.record.clone(), *why);
                (None, false)
            }
            (None, None) => (None, false),
        };
        let Some((latitude, longitude)) = at else {
            shown.unplaced.push(asked.record.clone());
            continue;
        };
        let nearly = if near {
            shown.approximate.push(asked.record.clone());
            request.approximate.trim()
        } else {
            ""
        };
        // Some ten metres: closer than two pins can be told apart.
        let same = |other: &Pin| {
            (other.latitude - latitude).abs() < 1e-4 && (other.longitude - longitude).abs() < 1e-4
        };
        let beside = pins.iter().filter(|(_, other)| same(other)).count();
        let name: String = name
            .chars()
            .filter(|character| !character.is_control())
            .take(MAX_NAME)
            .collect();
        if let Some(address) = &place.address {
            let address = Destination(place.path.clone(), address.clone());
            shown.addresses.insert(asked.record.clone(), address);
        }
        let number_text = number.to_string();
        let detail = asked.detail.trim();
        let label = [number_text.as_str(), name.trim(), detail, nearly]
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
    shown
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
        drop(state);
        if let Some(positions) = self.service.0.positions.get() {
            positions.front(active);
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
                .shown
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
            approximate: "approximate position".to_owned(),
            retry: false,
        }
    }

    fn place(record: &str, name: &str, at: Option<(f64, f64)>) -> RecordPlace {
        RecordPlace {
            record: record.to_owned(),
            name: name.to_owned(),
            path: AddressPath::own("example.work:place"),
            at,
            address: None,
        }
    }

    #[test]
    fn ways_are_counted_over_an_hour() {
        let start = tokio::time::Instant::now();
        let mut recent = Recent::default();
        for minute in 0..MAX_ROUTES_WITHIN as u64 {
            let now = start + Duration::from_secs(60 * minute);
            assert!(recent.has_room(now), "{minute}");
            recent.0.push_back(now);
        }
        assert!(!recent.has_room(start + ROUTES_WITHIN - Duration::from_secs(1)));
        // The first one is an hour old: there is room for one.
        let later = start + ROUTES_WITHIN;
        assert!(recent.has_room(later));
        recent.0.push_back(later);
        assert!(!recent.has_room(later));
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
        let shown = pins(&request, &places, &BTreeMap::new());
        // "c" was not read: nothing is known of its position.
        assert_eq!(shown.unplaced, ["b"]);
        assert!(shown.approximate.is_empty() && shown.missing.is_empty());
        let drawn = shown.pins;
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
    fn an_address_looked_up_has_a_pin_that_says_when_it_is_approximate() {
        let request = request(["a", "b", "c", "d"].map(|id| asked(id, "09:00")).to_vec());
        let places = [
            place("a", "Saved", Some((38.7, -9.1))),
            place("b", "Door", None),
            place("c", "Street", None),
            place("d", "Vague", None),
        ];
        let at = |precise| Known::At {
            latitude: 39.1,
            longitude: -9.3,
            precise,
        };
        let found = BTreeMap::from([
            // Saved coordinates win over anything found.
            ("a".to_owned(), at(false)),
            ("b".to_owned(), at(true)),
            ("c".to_owned(), at(false)),
            ("d".to_owned(), Known::Missing(Missing::NotFound)),
        ]);
        let shown = pins(&request, &places, &found);
        let labels: Vec<_> = shown
            .pins
            .iter()
            .map(|(_, pin)| pin.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "1, Saved, 09:00",
                "2, Door, 09:00",
                "3, Street, 09:00, approximate position"
            ]
        );
        assert_eq!(shown.pins[0].1.latitude, 38.7);
        assert_eq!(shown.approximate, ["c"]);
        assert_eq!(shown.unplaced, ["d"]);
        assert_eq!(shown.missing["d"], Missing::NotFound);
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
