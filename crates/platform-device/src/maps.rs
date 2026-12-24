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
    /// The number of the pin the page shows the details of.
    #[serde(default)]
    pub selected: Option<u32>,
}

/// Why the map does not do what the page asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MapError {
    #[error("no workspace is open")]
    NoWorkspace,
    #[error("the request is not one a map can draw")]
    Invalid,
    /// The object or its address field is not there for this member.
    #[error("there is nothing to show on a map here")]
    NotAvailable,
    /// The workspace is locked until it next syncs.
    #[error("the workspace is locked until it syncs")]
    Locked,
    /// The workspace closed, or another map replaced this one.
    #[error("the map is no longer shown")]
    Gone,
    #[error("the records could not be read")]
    Unread,
}

impl MapError {
    /// The stable error code.
    pub fn code(self) -> &'static str {
        match self {
            Self::NoWorkspace => "device.map_no_workspace",
            Self::Invalid => "device.map_invalid",
            Self::NotAvailable => "device.map_not_available",
            Self::Locked => "device.map_locked",
            Self::Gone => "device.map_gone",
            Self::Unread => "device.map_unread",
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
    pub pins: Vec<Pin>,
    pub view: MapView,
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
    /// Whether the phone could not load the picture under the pins.
    pub picture_missing: bool,
    /// The record whose pin was tapped, once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tapped: Option<String>,
}

/// A map the page has open.
struct Open {
    id: u64,
    request: MapRequest,
    view: MapView,
    /// The page's number of that view.
    turn: u64,
    /// Its pins, with the record each is for.
    pins: Vec<(String, Pin)>,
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
    change: u64,
}

impl Open {
    fn answer(&self) -> Answer {
        Answer {
            map: self.id,
            change: self.change,
            read: self.read,
            unread: self.unread,
            placed: if self.unread.is_none() {
                self.pins.iter().map(|(record, _)| record.clone()).collect()
            } else {
                Vec::new()
            },
            picture_missing: self.picture_missing,
            tapped: self.tapped.clone(),
        }
    }
}

#[derive(Default)]
struct State {
    /// The open workspace's engine, acting as its member.
    engine: Option<ObjectService>,
    open: Option<Open>,
    /// The id the last map was given. Never reused, so a late word about
    /// one map is never taken for another's.
    last: u64,
    /// Counts what may have changed a record, with or without a map.
    asks: u64,
    /// When what is drawn is next read again, and the number of that wait:
    /// a sooner one takes its place.
    pending: Option<(tokio::time::Instant, u64)>,
    waits: u64,
    /// The words of the last pages that left.
    left: VecDeque<String>,
    /// Counts the changes a read must not outlive: of the workspace and of
    /// what is asked. A read begun before one publishes nothing.
    round: u64,
}

/// What a read calls once it has read and before it publishes.
type ReadHook = Arc<dyn Fn() + Send + Sync>;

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
        Self::build(Some(Arc::new(hook)), TICK)
    }

    /// A service that gives up on a page [`SILENT_TICKS`] times `tick` after
    /// it stopped asking, for tests.
    pub fn with_tick(tick: Duration) -> Self {
        Self::build(None, tick)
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
                view: open.view.clone(),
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
            state.round += 1;
            state.engine = Some(engine);
            if same {
                if let Some(open) = &mut state.open {
                    open.unread = Some(Unread::Loading);
                    open.change += 1;
                }
            } else {
                state.open = None;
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
            state.round += 1;
            state.engine = None;
            state.open = None;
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
            state.round += 1;
            let Some(open) = &mut state.open else {
                return;
            };
            open.unread = Some(Unread::Loading);
            open.change += 1;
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

    /// Asks as a read that failed does, much later than a change; for tests.
    #[doc(hidden)]
    pub fn retry_later(&self) {
        self.ask_after(RETRY);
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
        let _reading = self.0.gate.read().await;
        let _ordered = self.0.order.lock().await;
        let (engine, id, request, round, asks) = {
            let state = locked(&self.0.state);
            let (Some(engine), Some(open)) = (&state.engine, &state.open) else {
                return;
            };
            let request = open.request.clone();
            (engine.clone(), open.id, request, state.round, state.asks)
        };
        let read = self.read(&engine, &request).await;
        let retry = matches!(read, Err(MapError::Unread));
        {
            let mut state = locked(&self.0.state);
            // The workspace changed while this read: what changed it reads
            // again.
            if state.round != round {
                return;
            }
            let Some(open) = state.open.as_mut().filter(|open| open.id == id) else {
                return;
            };
            let (pins, unread) = match read {
                Ok(pins) => (pins, None),
                Err(MapError::Locked) => (Vec::new(), Some(Unread::Locked)),
                Err(MapError::NotAvailable) => (Vec::new(), Some(Unread::NotAvailable)),
                Err(_) => (Vec::new(), Some(Unread::Failed)),
            };
            let differs = open.pins != pins || open.unread != unread;
            // What the pins do not show, such as another time or client,
            // is on the page's own list: it is told of every change once
            // this settled. A read that failed settles nothing.
            let tells = !retry && (differs || open.told != asks);
            if tells {
                open.told = asks;
                open.read += 1;
            }
            open.pins = pins;
            open.unread = unread;
            if differs || tells {
                open.change += 1;
            }
            self.publish(&state);
        }
        self.0.changes.notify_waiters();
        if retry {
            self.ask_after(RETRY);
        }
    }

    async fn read(
        &self,
        engine: &ObjectService,
        request: &MapRequest,
    ) -> Result<Vec<(String, Pin)>, MapError> {
        // A workspace that lives on the phone only has no lease and never
        // locks.
        match engine.lease().await {
            Ok(lease) if lease.locked => return Err(MapError::Locked),
            Ok(_) | Err(ObjectError::PermissionDenied) => {}
            Err(error) => return Err(refused(&error)),
        }
        let ids: Vec<String> = request.pins.iter().map(|pin| pin.record.clone()).collect();
        let places = engine
            .record_places(&request.object, &request.address, &ids)
            .await
            .map_err(|error| refused(&error))?;
        if let Some(hook) = &self.0.hook {
            hook();
        }
        Ok(pins(request, &places))
    }

    /// Draws what the page asks for, in place of any map before it, once
    /// it says where ([`Self::view`]). Answers which records have a pin.
    pub async fn show(&self, request: MapRequest) -> Result<Answer, MapError> {
        sound(&request)?;
        let _reading = self.0.gate.read().await;
        let _ordered = self.0.order.lock().await;
        let (engine, round, asks) = {
            let state = locked(&self.0.state);
            let engine = state.engine.clone().ok_or(MapError::NoWorkspace)?;
            if state.left.contains(&request.page) {
                return Err(MapError::Gone);
            }
            (engine, state.round, state.asks)
        };
        let read = self.read(&engine, &request).await;
        let (mut fresh, mut missed) = (false, false);
        let answer = {
            let mut state = locked(&self.0.state);
            // Closed or changed while this read, or its page left.
            if state.round != round || state.left.contains(&request.page) {
                return Err(MapError::Gone);
            }
            let before = state.open.take();
            match read {
                Ok(pins) => {
                    let mut open = match before.filter(|open| open.request.page == request.page) {
                        Some(mut open) => {
                            open.change += 1;
                            open
                        }
                        None => {
                            state.last += 1;
                            Open {
                                id: state.last,
                                request: request.clone(),
                                view: MapView::default(),
                                turn: 0,
                                pins: Vec::new(),
                                unread: None,
                                read: 0,
                                told: asks,
                                waiting: 0,
                                silent: 0,
                                picture_missing: false,
                                tapped: None,
                                change: 1,
                            }
                        }
                    };
                    open.request = request;
                    open.pins = pins;
                    open.unread = None;
                    // Of a pin of the records before these.
                    open.tapped = None;
                    let answer = open.answer();
                    fresh = open.change == 1;
                    missed = fresh && state.asks != asks;
                    state.open = Some(open);
                    self.publish(&state);
                    Ok(answer)
                }
                Err(error) => {
                    self.publish(&state);
                    Err(error)
                }
            }
        };
        self.0.changes.notify_waiters();
        if let Some(answer) = answer.as_ref().ok().filter(|_| fresh) {
            self.listen_for_page(answer.map);
        }
        if missed {
            // Something changed while no map was open to be read again.
            self.ask_after(SETTLE);
        }
        answer
    }

    /// Ends the map `map` once its page stops asking what changed: a page
    /// that is gone may never have said so.
    fn listen_for_page(&self, map: u64) {
        let service = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(service.0.tick).await;
                {
                    let mut state = locked(&service.0.state);
                    let Some(open) = state.open.as_mut().filter(|open| open.id == map) else {
                        return;
                    };
                    open.silent = if open.waiting > 0 { 0 } else { open.silent + 1 };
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
            let mut state = locked(&self.0.state);
            if !state.left.iter().any(|left| left == page) {
                if state.left.len() >= LEFT {
                    state.left.pop_front();
                }
                state.left.push_back(page.to_owned());
            }
        }
        self.end(|open| open.request.page == page);
    }

    /// The page itself was loaded again, or is gone: whatever it showed.
    pub fn page_loaded(&self) {
        // A map still being read for the page before it is not shown.
        locked(&self.0.state).round += 1;
        self.end(|_| true);
    }

    fn end(&self, which: impl Fn(&Open) -> bool) {
        {
            let mut state = locked(&self.0.state);
            if !state.open.as_ref().is_some_and(which) {
                return;
            }
            state.open = None;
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
                    let answer = open.answer();
                    open.tapped = None;
                    return Ok(Some(answer));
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

fn refused(error: &ObjectError) -> MapError {
    match error {
        ObjectError::Conflict(LEASE_EXPIRED) => MapError::Locked,
        ObjectError::NotFound | ObjectError::PermissionDenied | ObjectError::Validation(_) => {
            MapError::NotAvailable
        }
        _ => MapError::Unread,
    }
}

/// Whether a map can draw `request`: some records, each once, not too
/// many, with short plain words.
fn sound(request: &MapRequest) -> Result<(), MapError> {
    let id = |text: &str| !text.is_empty() && text.chars().count() <= MAX_ID;
    let mut records = BTreeSet::new();
    let good = id(&request.page)
        && id(&request.object)
        && id(&request.address)
        && !request.pins.is_empty()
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
/// place in the request, so a record without one keeps its number.
fn pins(request: &MapRequest, places: &[RecordPlace]) -> Vec<(String, Pin)> {
    let mut pins: Vec<(String, Pin)> = Vec::new();
    for (number, asked) in (1u32..).zip(&request.pins) {
        let Some((name, (latitude, longitude))) = places
            .iter()
            .find(|place| place.record == asked.record)
            .and_then(|place| Some((&place.name, place.at?)))
        else {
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
    pins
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

    /// The member tapped the pin `number` of the map `map`.
    pub fn tapped(&self, map: u64, number: u32) {
        self.service.heard(map, |open| {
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
        let drawn = pins(&request, &places);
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
        assert_eq!(sound(&many(0)), Err(MapError::Invalid));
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
