//! The activity in progress (ADR 0054 §2-§4): while one of the member's own
//! records is in progress, the phone shows a label and the time elapsed
//! since it started, on its lock screen and in the Dynamic Island. It is
//! display only: nothing here writes a record.
//!
//! The shell's side is this service. It decides **what the phone shows**,
//! from what the open workspace's plugins declare
//! (`[[progress_activities]]`) and what the engine answers as the member
//! ([`ObjectService::progress_candidates`]); a native plugin holding
//! `device.activity` ([`crate::capabilities`]) hands it to the OS.
//!
//! - **Off until the member turns it on**, per device and per declaration
//!   ([`ActivitySettings`]), kept with the device's own session or local
//!   workspace entry, never in the workspace: no administrator and no
//!   server can set it.
//! - **What is handed over** ([`Showing`]): the declaring plugin's fixed
//!   label in the member's language, the time the record started, and a
//!   random token made here. No id, no name, no address and no status.
//! - **One activity**, for the earliest started of the member's records
//!   in progress; when that one ends, the next takes its place. A start
//!   in the future counts as now. A plugin may also declare the state
//!   before: a record in it is shown, under its own label and start, only
//!   while none is in progress. When that record moves on, the activity
//!   does too, in one step: what is published is replaced, never emptied
//!   in between.
//! - **About when the member arrives** is held here, and only here
//!   ([`ActivityService::arrives`]): worked out once, from a route the member
//!   asked for, and kept in memory for that record while it leads to the same
//!   address and has not left the state it was in. The page's card and route
//!   screen read it ([`ActivityService::arrival`]), and what the phone shows
//!   for an earlier state carries it, so they never disagree. Once the time
//!   has passed it is forgotten. No position is ever here.
//! - **Nothing is shown** once the member turned it off, signed out or
//!   closed the workspace, the device was wiped, the lease locked, the
//!   plugin went out of service, or the record is done, deleted, no longer
//!   theirs or no longer readable ([`ActivityService::closed`],
//!   [`ActivityService::refresh`]). The answer then is "nothing", which
//!   the native plugin reads as "end the activity". Until the app knows
//!   what is open (a launch behind a locked phone) the answer is
//!   *unknown*, and the plugin leaves the OS as it is.
//! - **Tapping it** tells the shell only that it was tapped
//!   ([`ActivityService::tapped`]). The web shell is then told which
//!   object's list to open ([`ActivityService::next_open`]); the OS never
//!   held that.

use chrono::{DateTime, Utc};
use platform_objects::progress_activities::{progress_texts, ProgressCandidate, ProgressOffer};
use platform_objects::record_places::AddressPath;
use platform_objects::{ObjectError, ObjectService};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a tap waits for the web shell to act on it.
pub const TAP_WAIT: Duration = Duration::from_secs(60);
/// How long a burst of changes waits before one refresh answers it.
const SETTLE: Duration = Duration::from_millis(300);
/// How long a page waits to read again what a tap was for, when it could
/// not be read.
const TAP_RETRY: Duration = Duration::from_millis(300);
/// How long [`ActivityService::before_leaving`] keeps the member waiting
/// at most.
const LEAVING_WAIT: Duration = Duration::from_secs(1);
/// Declarations a member may have on: far more than plugins declare.
const MAX_ON: usize = 16;

/// The longest the OS keeps an activity on the lock screen: eight hours, and
/// up to four more once it ended it. An arrival is handed over only while the
/// workspace's lease outlasts that, because the OS takes one moment at which
/// to draw what it shows anew.
const OS_KEEPS: chrono::TimeDelta = chrono::TimeDelta::hours(12);
/// The longest way an arrival is held for, in seconds. What is shown is a
/// time of the clock without its day: of a longer way it would say another
/// day's as today's.
pub const MAX_TRAVEL: u32 = 12 * 60 * 60;
/// Records an arrival is remembered for.
const MAX_ARRIVALS: usize = 8;

/// The lease error a locked replica answers every read with.
const LEASE_EXPIRED: &str = "sync.lease_expired";

/// The member's choice on this device. Never synced, never in a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySettings {
    /// The declarations (`<plugin>:<name>`) the member turned on. None
    /// until they turn one on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<String>,
    /// The language the label is written in: the one the member reads the
    /// app in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

impl ActivitySettings {
    /// Whether the entry needs keeping: anything but the defaults.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the member turned the declaration `activity` on.
    pub fn is_on(&self, activity: &str) -> bool {
        self.on.iter().any(|on| on == activity)
    }

    /// The settings with the declaration `activity` turned on or off.
    /// Turning one on past [`Self::holds_more`] changes nothing: ask it
    /// first.
    pub fn turned(mut self, activity: &str, on: bool) -> Self {
        let was_on = self.is_on(activity);
        self.on.retain(|known| known != activity);
        if on && (was_on || self.on.len() < MAX_ON) {
            self.on.push(activity.to_owned());
            self.on.sort_unstable();
        }
        self
    }

    /// Whether one more declaration can be turned on.
    pub fn holds_more(&self) -> bool {
        self.on.len() < MAX_ON
    }

    fn language(&self) -> &str {
        self.language.as_deref().unwrap_or("en")
    }
}

/// About when the member arrives, with the words around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arriving {
    /// The declaring plugin's words, in the member's language, with `{time}`
    /// where the OS writes the time as the member's clock does.
    pub text: String,
    /// Seconds since the Unix epoch.
    pub at: i64,
}

/// What the OS is handed, and all it is handed: the label, when the
/// record started, about when the member arrives while that is known, when
/// what is shown stops being known to be true, and a token that says nothing
/// about what it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Showing {
    /// The declaring plugin's label, in the member's language.
    pub label: String,
    /// Seconds since the Unix epoch: never after now.
    pub since: i64,
    /// About when the member arrives; only before it is in progress.
    pub arrival: Option<Arriving>,
    /// Seconds since the Unix epoch. With an arrival, that moment: from then
    /// on the OS shows the label and the start without it. Without one, when
    /// the workspace's lease runs out unless the device reaches its server
    /// first: from then on the OS shows neither the label nor the time. None
    /// for a workspace that lives on the device only, which has no lease.
    pub stale_at: Option<i64>,
    /// Thirty-two random hexadecimal digits.
    pub token: String,
}

fn new_token() -> Option<String> {
    use ring::rand::SecureRandom;
    let mut token = [0_u8; 16];
    ring::rand::SystemRandom::new().fill(&mut token).ok()?;
    Some(token.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The record to show among `candidates`, which are in order of start:
/// the earliest started whose declaration the member turned on, and only
/// when there is none, the one last to enter an earlier state.
pub fn chosen<'a>(
    candidates: &'a [ProgressCandidate],
    settings: &ActivitySettings,
    now: DateTime<Utc>,
) -> Option<&'a ProgressCandidate> {
    candidates
        .iter()
        .filter(|candidate| settings.is_on(&candidate.activity))
        .min_by(|a, b| a.order(now).cmp(&b.order(now)))
}

/// When the activity counts from: the record's start, or `now` when the
/// start is after it.
pub fn clamped(since: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    since.min(now).timestamp()
}

/// A declaration, as the settings screen and a record's page need it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivityOffer {
    /// The declaration: `<plugin>:<name>`.
    pub id: String,
    /// What the member's switch says, in their language.
    pub setting: String,
    /// What the lock screen shows, in their language.
    pub label: String,
    pub enabled: bool,
    /// The object, the picklist and its values that say a record is in
    /// progress, and the field it has been since: what a record's page
    /// needs to show the same.
    pub object: String,
    pub when_field: String,
    pub when_values: Vec<String>,
    pub since_field: String,
    /// The state before it, under the same switch, when there is one.
    pub earlier: Option<EarlierState>,
}

/// The state before a declaration's own, of the same picklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EarlierState {
    pub label: String,
    pub when_values: Vec<String>,
    pub since_field: String,
    /// Whether it also shows about when the member arrives, once known.
    pub arrival: bool,
}

/// What the settings screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActivityStatus {
    /// The declarations the open workspace has for this member.
    pub activities: Vec<ActivityOffer>,
    /// Whether the phone is asked to show an activity now.
    pub showing: bool,
}

/// Why the member's setting was not changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActivitySettingsError {
    /// No workspace is open to keep the setting with.
    #[error("no workspace is open")]
    NoWorkspace,
    /// The open workspace has no such declaration for this member.
    #[error("the workspace has no such activity for this member")]
    NotOffered,
    /// The device could not keep the setting.
    #[error("the setting could not be kept on this device")]
    NotSaved,
    /// The member already has as many on as the device keeps.
    #[error("too many activities are turned on")]
    TooMany,
}

impl ActivitySettingsError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoWorkspace => "activity.no_workspace",
            Self::NotOffered => "activity.not_offered",
            Self::NotSaved => "activity.not_saved",
            Self::TooMany => "activity.too_many",
        }
    }
}

/// The record the phone shows, which never leaves the shell.
struct Shown {
    activity: String,
    object: String,
    record: String,
    /// Whether it is shown in its declaration's earlier state.
    earlier: bool,
    token: String,
    /// The start the record holds.
    start: DateTime<Utc>,
    /// What the OS counts from: the record's start, or the moment it was
    /// first shown when its start was after that.
    since: i64,
}

/// Where a way leads: the record, by the address the member travels to.
#[derive(Clone, PartialEq, Eq)]
pub struct Way {
    /// The object, by API name, and the record's public id.
    pub object: String,
    pub record: String,
    /// The address field, or the key a card's map or journey gave.
    pub address: String,
}

/// The address a way led to when it was asked for. It leaves the shell for
/// nobody.
#[derive(Clone, PartialEq)]
pub struct Destination(pub AddressPath, pub Value);

/// Says neither which record nor where, wherever it is logged.
impl fmt::Debug for Destination {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Destination")
    }
}

/// About when the member arrives, as the page is told it: seconds since the
/// Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Arrival {
    pub arrives_at: i64,
}

/// An arrival as it was when a read began.
type Held = (Way, Destination, Arrival);

/// One arrival the shell holds.
struct Expected {
    way: Way,
    to: Destination,
    arrival: Arrival,
    /// The start of the earlier state the record was in, once read: when it
    /// is in it anew, this is of the time before.
    start: Option<DateTime<Utc>>,
    /// The record was read and was not in the earlier state: the time is of
    /// no way that begins after that.
    elsewhere: bool,
}

impl Expected {
    /// Whether it still holds for the record as `candidates` has it.
    fn holds(&mut self, candidates: &[ProgressCandidate], now: DateTime<Utc>) -> bool {
        let mut known = candidates
            .iter()
            .filter(|known| known.object == self.way.object && known.record == self.way.record)
            .peekable();
        let listed = known.peek().is_some();
        let entered = known.find(|known| known.earlier).map(|known| known.since);
        self.arrival.arrives_at > now.timestamp()
            && match (self.start, entered) {
                (None, Some(entered)) => {
                    self.start = Some(entered);
                    !self.elsewhere
                }
                (Some(start), Some(entered)) => start == entered,
                // It moved on, or left the state it was in.
                (Some(_), None) => false,
                // Not in the state, or no declaration says so: the card may
                // still show it.
                (None, None) => {
                    self.elsewhere = true;
                    !listed
                }
            }
    }
}

#[derive(Default)]
struct State {
    /// The open workspace's engine, acting as its member.
    engine: Option<ObjectService>,
    settings: ActivitySettings,
    offers: Vec<ProgressOffer>,
    shown: Option<Shown>,
    /// About when the member arrives, by record, the last asked for last.
    expected: Vec<Expected>,
    /// When the activity was last tapped, until the web shell is told.
    tapped: Option<DateTime<Utc>>,
}

/// The clock the service reads, so tests can set the time.
pub type ActivityClock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    /// `None` until the app knows what is open; then exactly what the OS
    /// should show: an activity, or nothing.
    showing: tokio::sync::watch::Sender<Option<Option<Showing>>>,
    /// What the OS was last handed, and answered: `None` before the first.
    handed: tokio::sync::watch::Sender<Option<Option<Showing>>>,
    /// Reads of the engine hold it; closing a workspace waits for them, so
    /// none touches the workspace's files after they are closed or deleted.
    gate: tokio::sync::RwLock<()>,
    /// One refresh at a time, from its read to what it publishes: a read
    /// that began before a change never publishes after one that began
    /// after it.
    order: tokio::sync::Mutex<()>,
    asked: AtomicBool,
    taps: tokio::sync::Notify,
    /// The page that asked last for the next tap: an earlier one's request,
    /// left behind by a reload, gives way to it.
    page: AtomicU64,
    clock: ActivityClock,
    /// The carried plugins' manifests, which declare the activities and
    /// are the only source of their words.
    plugins: Vec<plugin_contract::Manifest>,
}

/// The shell's activity service: one for the app's lifetime.
#[derive(Clone)]
pub struct ActivityService(Arc<Inner>);

impl fmt::Debug for ActivityService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ActivityService")
    }
}

impl State {
    /// Whether what is shown was turned off, or everything is.
    fn off(&self) -> bool {
        match &self.shown {
            Some(shown) => !self.settings.is_on(&shown.activity),
            None => self.settings.on.is_empty(),
        }
    }
}

impl Default for ActivityService {
    fn default() -> Self {
        Self::new(Arc::new(Utc::now))
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ActivityService {
    /// A service over the plugins the app carries, reading `clock`.
    pub fn new(clock: ActivityClock) -> Self {
        Self::with_plugins(clock, crate::plugins::bundled_manifests())
    }

    /// A service over `plugins`, for tests of other declarations.
    pub fn with_plugins(clock: ActivityClock, plugins: Vec<plugin_contract::Manifest>) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            showing: tokio::sync::watch::channel(None).0,
            handed: tokio::sync::watch::channel(None).0,
            gate: tokio::sync::RwLock::new(()),
            order: tokio::sync::Mutex::new(()),
            asked: AtomicBool::new(false),
            taps: tokio::sync::Notify::new(),
            page: AtomicU64::new(0),
            clock,
            plugins,
        }))
    }

    fn now(&self) -> DateTime<Utc> {
        (self.0.clock)()
    }

    fn manifests(&self) -> Vec<&plugin_contract::Manifest> {
        self.0.plugins.iter().collect()
    }

    /// The member's settings for the workspace about to open, or as they
    /// just changed them. Turning off what is shown counts at once: it ends
    /// before anything is read, even while a slow read is still running.
    pub fn set_settings(&self, settings: ActivitySettings) {
        let mut state = locked(&self.0.state);
        state.settings = settings;
        if state.engine.is_some() && state.off() {
            state.shown = None;
            self.publish(None);
        }
    }

    pub fn settings(&self) -> ActivitySettings {
        locked(&self.0.state).settings.clone()
    }

    /// A workspace opened: `engine` reads it as its member. The open
    /// workspace also gets a new engine when its member's profile changes:
    /// the record shown is then still the one shown, with its token, so an
    /// activity the member swiped away stays away. The refresh reads it
    /// again as the member they are now, and ends it if they no longer may.
    pub fn opened(&self, engine: ObjectService) {
        {
            let mut state = locked(&self.0.state);
            let same = state.engine.as_ref().is_some_and(|open| {
                let (open, new) = (open.caller(), engine.caller());
                open.tenant_id() == new.tenant_id() && open.user_id() == new.user_id()
            });
            state.engine = Some(engine);
            state.offers.clear();
            if !same {
                state.shown = None;
                state.expected.clear();
            }
        }
        self.ask();
        // A tap that came before the workspace opened is read now.
        self.0.taps.notify_waiters();
    }

    /// The workspace closed: the member signed out or closed it, or the
    /// device was wiped. Nothing is shown from now on.
    pub fn closed(&self) {
        let mut state = locked(&self.0.state);
        *state = State::default();
        self.publish(None);
    }

    /// The workspace is no longer open, and nobody closed it: it failed to
    /// open, the app is starting, or the app is quitting with the member
    /// still signed in. Nothing is read; what the phone shows stays as it
    /// is, and the next launch ends it if it is no longer true.
    pub fn detached(&self) {
        let mut state = locked(&self.0.state);
        state.engine = None;
        state.offers.clear();
        state.shown = None;
        state.expected.clear();
    }

    /// Waits for the engine reads that began before [`Self::closed`]. The
    /// controller calls it before a workspace's files are closed or deleted.
    pub async fn drained(&self) {
        drop(self.0.gate.write().await);
    }

    /// The phone is unlocked and the app knows what it holds: with no
    /// workspace open, nothing is shown.
    pub fn settle(&self) {
        let state = locked(&self.0.state);
        if state.engine.is_none() {
            self.publish(None);
        }
    }

    /// Makes `showing` what the phone shows. Called with the state locked,
    /// so what was made from it is never published after a later close or
    /// turn-off.
    fn publish(&self, showing: Option<Showing>) {
        self.0.showing.send_if_modified(|current| {
            let changed = current.as_ref() != Some(&showing);
            if changed {
                *current = Some(showing);
            }
            changed
        });
    }

    /// What the phone should show now: `None` while it is not yet known,
    /// `Some(None)` for nothing.
    pub fn showing(&self) -> Option<Option<Showing>> {
        self.0.showing.borrow().clone()
    }

    /// Follows what the phone should show.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<Option<Option<Showing>>> {
        let mut receiver = self.0.showing.subscribe();
        // What it is now is the subscriber's first change.
        receiver.mark_changed();
        receiver
    }

    /// Asks for a refresh soon, once for a burst of changes. Outside a
    /// runtime it does nothing: the next ask inside one catches up.
    pub fn ask(&self) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.0.asked.swap(true, Ordering::SeqCst) {
            return;
        }
        let service = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(SETTLE).await;
            service.0.asked.store(false, Ordering::SeqCst);
            service.refresh().await;
        });
    }

    /// The app came in front of the member: what the phone should show is
    /// read again and handed to the OS again even when it is the same,
    /// since the OS starts an activity only with the app in front, and
    /// ends one itself after its own limit.
    pub async fn forward(&self) {
        self.refresh().await;
        self.0.showing.send_if_modified(|current| current.is_some());
    }

    /// The app is about to open another app over itself. The OS starts an
    /// activity only for an app in front, so what a change just made true
    /// is read and handed over first, rather than when the member next
    /// comes back. It waits until the OS answered, whatever it answered,
    /// and never longer than [`LEAVING_WAIT`]: what the member asked for
    /// opens either way. With everything off it does nothing.
    pub async fn before_leaving(&self) {
        if self.settings().on.is_empty() {
            return;
        }
        let mut handed = self.0.handed.subscribe();
        // Too slow, or the app is closing: it is handed when the app next
        // comes in front.
        let _ = tokio::time::timeout(LEAVING_WAIT, async {
            if self.refresh().await {
                let showing = self.showing();
                let _ = handed.wait_for(|handed| *handed == showing).await;
            }
        })
        .await;
    }

    /// Reads, as the member, what the phone should show now. With no
    /// workspace open the answer is left as it is: [`Self::closed`] and
    /// [`Self::settle`] make it "nothing". A locked lease makes it
    /// nothing; any other failure (the phone locked the workspace's file)
    /// leaves it.
    /// Answers whether what was read counted: `false` when it failed, or
    /// the workspace closed meanwhile.
    pub async fn refresh(&self) -> bool {
        let _reading = self.0.gate.read().await;
        // Held until this refresh has published: see `Inner::order`.
        let _ordered = self.0.order.lock().await;
        let engine = {
            let mut state = locked(&self.0.state);
            let Some(engine) = state.engine.clone() else {
                return false;
            };
            // Off, or the declaration of what is shown was turned off:
            // nothing is shown, whatever can or cannot be read. The read
            // below only says what else there is.
            if state.off() {
                state.shown = None;
                self.publish(None);
            }
            engine
        };
        // An arrival that comes while this reads is of a later moment than
        // what it reads: the next refresh looks at it.
        let held: Vec<Held> = locked(&self.0.state)
            .expected
            .iter()
            .map(|known| (known.way.clone(), known.to.clone(), known.arrival))
            .collect();
        let read = match self.read(&engine).await {
            Ok(answer) => Self::still_lead(&engine, held)
                .await
                .map(|held| (answer, held)),
            Err(error) => Err(error),
        };
        let now = self.now();
        let mut state = locked(&self.0.state);
        // The workspace closed while this read: its answer is nobody's.
        if state.engine.is_none() {
            return false;
        }
        let (candidate, stale_at) = match read {
            Ok(((answer, stale_at), held)) => {
                state.offers = answer.offers;
                state.expected.retain_mut(|expected| {
                    let read = held.iter().find(|((way, to, arrival), _)| {
                        *way == expected.way && *to == expected.to && *arrival == expected.arrival
                    });
                    read.is_none_or(|(_, leads_there)| {
                        *leads_there && expected.holds(&answer.candidates, now)
                    })
                });
                // The setting as it is now: it may have changed meanwhile.
                (
                    chosen(&answer.candidates, &state.settings, now).cloned(),
                    stale_at,
                )
            }
            // Locked: what was known of its records goes with them.
            Err(ObjectError::Conflict(LEASE_EXPIRED)) => {
                state.expected.clear();
                (None, None)
            }
            Err(error) => {
                tracing::debug!(%error, "the activity in progress was not refreshed");
                return false;
            }
        };
        let showing =
            candidate.and_then(|candidate| self.show(&mut state, &candidate, now, stale_at));
        if showing.is_none() {
            state.shown = None;
        }
        self.publish(showing);
        true
    }

    /// What the OS is handed for `candidate`: the same token while the
    /// same record is shown in the same state, a new one for another. So a
    /// member who took the earlier state off the lock screen is shown the
    /// record again once it is in progress.
    fn show(
        &self,
        state: &mut State,
        candidate: &ProgressCandidate,
        now: DateTime<Utc>,
        stale_at: Option<DateTime<Utc>>,
    ) -> Option<Showing> {
        let texts = progress_texts(
            &self.manifests(),
            &candidate.activity,
            state.settings.language(),
        )?;
        let arrival = texts
            .arrival
            .filter(|_| candidate.earlier)
            .and_then(|text| {
                let outlasts = stale_at.is_none_or(|stale_at| stale_at >= now + OS_KEEPS);
                let expected = state.expected.iter().find(|expected| {
                    expected.way.object == candidate.object
                        && expected.way.record == candidate.record
                })?;
                outlasts.then_some(Arriving {
                    text,
                    at: expected.arrival.arrives_at,
                })
            });
        let label = if candidate.earlier {
            texts.earlier?
        } else {
            texts.label
        };
        let since = clamped(candidate.since, now);
        let (token, since) = match &state.shown {
            Some(shown)
                if shown.activity == candidate.activity
                    && shown.object == candidate.object
                    && shown.record == candidate.record
                    && shown.earlier == candidate.earlier =>
            {
                // A start still in the future keeps the moment it was
                // first shown: the count does not start again each time
                // this is read. One that was changed is counted anew.
                let since = if shown.start == candidate.since {
                    since.min(shown.since)
                } else {
                    since
                };
                (shown.token.clone(), since)
            }
            _ => (new_token()?, since),
        };
        state.shown = Some(Shown {
            activity: candidate.activity.clone(),
            object: candidate.object.clone(),
            record: candidate.record.clone(),
            earlier: candidate.earlier,
            token: token.clone(),
            start: candidate.since,
            since,
        });
        Some(Showing {
            label,
            since,
            stale_at: match &arrival {
                Some(arrival) => Some(arrival.at),
                None => stale_at.map(|at| at.timestamp()),
            },
            arrival,
            token,
        })
    }

    /// Whether each way of `held` still leads where it did, as the member
    /// reads it now.
    async fn still_lead(
        engine: &ObjectService,
        held: Vec<Held>,
    ) -> Result<Vec<(Held, bool)>, ObjectError> {
        let mut read = Vec::with_capacity(held.len());
        for known in held {
            let leads_there = Self::destination(engine, &known.0).await?.as_ref() == Some(&known.1);
            read.push((known, leads_there));
        }
        Ok(read)
    }

    async fn destination(
        engine: &ObjectService,
        way: &Way,
    ) -> Result<Option<Destination>, ObjectError> {
        let found = engine
            .record_destination(&way.object, &way.address, &way.record)
            .await?;
        Ok(found.map(|(path, address)| Destination(path, address)))
    }

    /// The member asked for the way `way`, it leads to `to` and takes
    /// `seconds` from now: about when they arrive, held from here on in the
    /// place of what was known before, and handed to the phone at once.
    /// `None` when nothing is held: it takes longer than [`MAX_TRAVEL`],
    /// `still_asked` says no, or the record is not as it was.
    ///
    /// `still_asked` is looked at in the same moment as it is stored, so
    /// whoever makes it false and then forgets ([`Self::forget_arrivals`],
    /// [`Self::closed`]) leaves none behind.
    pub async fn arrives(
        &self,
        way: Way,
        to: Destination,
        seconds: u32,
        still_asked: impl FnOnce() -> bool,
    ) -> Option<Arrival> {
        let arrival = Arrival {
            arrives_at: self.now().timestamp() + i64::from(seconds),
        };
        {
            let mut state = locked(&self.0.state);
            if state.engine.is_none() || !still_asked() {
                return None;
            }
            state.expected.retain(|expected| {
                expected.way.object != way.object || expected.way.record != way.record
            });
            if seconds <= MAX_TRAVEL {
                if state.expected.len() >= MAX_ARRIVALS {
                    state.expected.remove(0);
                }
                state.expected.push(Expected {
                    way: way.clone(),
                    to,
                    arrival,
                    start: None,
                    elsewhere: false,
                });
            }
        }
        self.refresh().await;
        if seconds <= MAX_TRAVEL {
            self.when_passed(seconds);
        }
        locked(&self.0.state)
            .expected
            .iter()
            .find(|expected| expected.way == way && expected.arrival == arrival)
            .map(|expected| expected.arrival)
    }

    /// Reads again once an arrival has passed, for an app that still runs:
    /// it is forgotten then.
    fn when_passed(&self, seconds: u32) {
        let service = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(u64::from(seconds) + 1)).await;
            if let Some(service) = service.upgrade() {
                Self(service).refresh().await;
            }
        });
    }

    /// About when the member arrives at `record`, read against the record as
    /// it is now; `None` when that is not known, or has passed.
    pub async fn arrival(&self, record: &str) -> Option<Arrival> {
        self.refresh().await;
        let now = self.now().timestamp();
        locked(&self.0.state)
            .expected
            .iter()
            .find(|expected| expected.way.record == record)
            .map(|expected| expected.arrival)
            .filter(|arrival| arrival.arrives_at > now)
    }

    /// The member took back their yes to ways from where they are: what one
    /// said is forgotten with it.
    pub async fn forget_arrivals(&self) {
        let held = !std::mem::take(&mut locked(&self.0.state).expected).is_empty();
        if held {
            self.refresh().await;
        }
    }

    /// The member's records in progress, and when the workspace's lease
    /// runs out.
    async fn read(
        &self,
        engine: &ObjectService,
    ) -> Result<
        (
            platform_objects::progress_activities::ProgressAnswer,
            Option<DateTime<Utc>>,
        ),
        ObjectError,
    > {
        // A standalone workspace has no lease and never locks.
        let stale_at = match engine.lease().await {
            Ok(lease) if lease.locked => return Err(ObjectError::Conflict(LEASE_EXPIRED)),
            Ok(lease) => lease.expires_at,
            Err(ObjectError::PermissionDenied) => None,
            Err(error) => return Err(error),
        };
        let answer = engine.progress_candidates(&self.manifests()).await?;
        Ok((answer, stale_at))
    }

    /// What the settings screen and a record's page show, worded in
    /// `language`, or in the member's own when none is given.
    pub fn status(&self, language: Option<&str>) -> ActivityStatus {
        let state = locked(&self.0.state);
        let language = language.unwrap_or_else(|| state.settings.language());
        let plugins = self.manifests();
        let activities = if state.engine.is_some() {
            state
                .offers
                .iter()
                .filter_map(|offer| {
                    let texts = progress_texts(&plugins, &offer.activity, language)?;
                    Some(ActivityOffer {
                        id: offer.activity.clone(),
                        setting: texts.setting,
                        label: texts.label,
                        enabled: state.settings.is_on(&offer.activity),
                        object: offer.object.clone(),
                        when_field: offer.when_field.clone(),
                        when_values: offer.when_values.clone(),
                        since_field: offer.since_field.clone(),
                        earlier: offer.earlier.as_ref().zip(texts.earlier).map(
                            |(earlier, label)| EarlierState {
                                label,
                                arrival: texts.arrival.is_some(),
                                when_values: earlier.when_values.clone(),
                                since_field: earlier.since_field.clone(),
                            },
                        ),
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        ActivityStatus {
            activities,
            showing: state.shown.is_some(),
        }
    }

    /// Whether the open workspace has the declaration `activity` for this
    /// member, as last read.
    pub fn offers(&self, activity: &str) -> bool {
        let state = locked(&self.0.state);
        state.engine.is_some() && state.offers.iter().any(|offer| offer.activity == activity)
    }

    /// The native plugin reports that the member tapped the activity.
    /// Nothing is read or written here: the tap waits for the web shell.
    pub fn tapped(&self) {
        locked(&self.0.state).tapped = Some(self.now());
        self.0.taps.notify_waiters();
    }

    /// The object whose list the web shell opens after a tap, waiting up
    /// to `wait` for one: the object of the record shown, by API name. A
    /// tap with no workspace open waits for one; a tap older than
    /// [`TAP_WAIT`], or with nothing shown, opens nothing. When what is
    /// shown cannot be read yet, it is read again until `wait` is over, and
    /// the tap is kept for the next request.
    ///
    /// One page asks at a time: the newest request is the one answered, and
    /// an older one, left behind by a reload, answers `None` at once and
    /// leaves the tap.
    pub async fn next_open(&self, wait: Duration) -> Option<String> {
        let deadline = tokio::time::Instant::now() + wait;
        let page = self.0.page.fetch_add(1, Ordering::SeqCst) + 1;
        let replaced = || self.0.page.load(Ordering::SeqCst) != page;
        self.0.taps.notify_waiters();
        loop {
            let notified = self.0.taps.notified();
            tokio::pin!(notified);
            // Listening before looking: a tap between the two is heard.
            notified.as_mut().enable();
            let tapped = {
                let state = locked(&self.0.state);
                if replaced() {
                    return None;
                }
                state.engine.as_ref().and(state.tapped)
            };
            let Some(at) = tapped else {
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    return None;
                }
                continue;
            };
            let waited = (self.now() - at).to_std().unwrap_or_default();
            let fresh = waited <= TAP_WAIT;
            // What is shown now, not when it was tapped.
            let read = fresh && self.refresh().await;
            // Taken only now: a page that replaced this one meanwhile
            // finds the tap still there.
            {
                let mut state = locked(&self.0.state);
                if replaced() {
                    return None;
                }
                if state.tapped != Some(at) {
                    continue;
                }
                let object = state.shown.as_ref().map(|shown| shown.object.clone());
                let object = object.filter(|_| fresh);
                // Nothing is shown, as read or with everything off:
                // otherwise that is not yet known.
                let known =
                    !fresh || state.settings.on.is_empty() || (read && state.engine.is_some());
                if object.is_some() || known {
                    state.tapped = None;
                    if object.is_some() {
                        return object;
                    }
                    continue;
                }
            }
            let again = deadline.min(tokio::time::Instant::now() + TAP_RETRY);
            if tokio::time::timeout_at(again, notified).await.is_err()
                && tokio::time::Instant::now() >= deadline
            {
                return None;
            }
        }
    }
}

/// What a native plugin holding `device.activity` reaches: what to show,
/// and a way to say the activity was tapped. It reads no record and learns
/// no name.
#[derive(Debug, Clone)]
pub struct ActivityHandle {
    service: ActivityService,
    showing: tokio::sync::watch::Receiver<Option<Option<Showing>>>,
}

/// The app is closing: what to show has no more changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivityEnded;

impl ActivityHandle {
    pub(crate) fn new(service: ActivityService) -> Self {
        let showing = service.subscribe();
        Self { service, showing }
    }

    /// What the OS should show once it is known, then each time it
    /// changes and each time the app comes in front: an activity, or
    /// `None` for nothing.
    pub async fn changed(&mut self) -> Result<Option<Showing>, ActivityEnded> {
        loop {
            self.showing.changed().await.map_err(|_| ActivityEnded)?;
            if let Some(showing) = self.showing.borrow_and_update().clone() {
                return Ok(showing);
            }
        }
    }

    /// The OS was handed `showing` and answered, whether or not it shows it.
    pub fn handed(&self, showing: Option<Showing>) {
        self.service.0.handed.send_replace(Some(showing));
    }

    /// The member tapped the activity.
    pub fn tapped(&self) {
        self.service.tapped();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hours(count: i64) -> chrono::Duration {
        chrono::Duration::hours(count)
    }

    fn candidate(activity: &str, record: &str, since: DateTime<Utc>) -> ProgressCandidate {
        ProgressCandidate {
            activity: activity.to_owned(),
            object: "example.work:task".to_owned(),
            record: record.to_owned(),
            earlier: false,
            since,
        }
    }

    #[test]
    fn a_record_in_progress_is_chosen_first_then_the_one_last_in_an_earlier_state() {
        let now = Utc::now();
        let on = ActivitySettings::default()
            .turned("example.work:task_in_progress", true)
            .turned("example.work:other", true);
        let before = |record: &str, count| ProgressCandidate {
            earlier: true,
            ..candidate("example.work:other", record, now - hours(count))
        };
        let candidates = [
            candidate("example.work:task_in_progress", "tsk3", now - hours(1)),
            before("tsk1", 26),
            before("tsk2", 0),
        ];
        let picked = |some: &[ProgressCandidate]| chosen(some, &on, now).map(|c| c.record.clone());
        assert_eq!(picked(&candidates).as_deref(), Some("tsk3"));
        // One left in the earlier state yesterday does not hide today's.
        assert_eq!(picked(&candidates[1..]).as_deref(), Some("tsk2"));
        // A start in the future counts as now: it is no later than one
        // that is now.
        let future = [before("tsk5", -3), before("tsk4", 0), before("tsk6", 1)];
        assert_eq!(picked(&future).as_deref(), Some("tsk4"));
    }

    #[test]
    fn the_earliest_started_of_what_is_turned_on_is_chosen() {
        let now = Utc::now();
        let candidates = [
            candidate("example.work:other", "tsk1", now - hours(5)),
            candidate("example.work:task_in_progress", "tsk3", now - hours(1)),
            candidate("example.work:task_in_progress", "tsk2", now - hours(2)),
        ];
        let off = ActivitySettings::default();
        assert!(chosen(&candidates, &off, now).is_none());
        let on = off.turned("example.work:task_in_progress", true);
        assert_eq!(
            chosen(&candidates, &on, now).map(|c| c.record.as_str()),
            Some("tsk2")
        );
        let both = on.clone().turned("example.work:other", true);
        assert_eq!(
            chosen(&candidates, &both, now).map(|c| c.record.as_str()),
            Some("tsk1")
        );
        assert!(chosen(
            &candidates,
            &on.turned("example.work:task_in_progress", false),
            now
        )
        .is_none());
    }

    #[test]
    fn a_start_in_the_future_counts_as_now() {
        let now = Utc::now();
        assert_eq!(clamped(now + hours(3), now), now.timestamp());
        assert_eq!(clamped(now - hours(3), now), (now - hours(3)).timestamp());
    }

    #[test]
    fn turning_a_declaration_on_and_off_keeps_each_once() {
        let settings = ActivitySettings::default()
            .turned("b:two", true)
            .turned("a:one", true)
            .turned("b:two", true);
        assert_eq!(settings.on, ["a:one", "b:two"]);
        assert!(settings.is_on("a:one") && !settings.is_on("c:three"));
        let off = settings.turned("a:one", false).turned("b:two", false);
        assert!(off.is_default());
        // A session saved before the setting existed starts with it off.
        let saved: ActivitySettings = serde_json::from_str("{}").expect("settings");
        assert!(saved.is_default());
    }

    #[test]
    fn a_token_is_random_and_names_nothing() {
        let (first, second) = (new_token().expect("token"), new_token().expect("token"));
        assert_eq!(first.len(), 32);
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }
}
