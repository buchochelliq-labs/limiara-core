//! Reminders (ADR 0054 §2, §3, §5): some minutes before one of the
//! member's own records is due to start, the phone shows a notice it wrote
//! itself. Nothing here writes a record, and no server takes part.
//!
//! The shell's side is this service. It decides **which notices the phone
//! holds**, from what the open workspace's plugins declare
//! (`[[reminders]]`) and what the engine answers as the member
//! ([`ObjectService::reminder_candidates`]); a native plugin holding
//! `device.notices` ([`crate::capabilities`]) hands them to the OS.
//!
//! - **Off until the member turns it on**, per device and per declaration
//!   ([`ReminderSettings`]), kept with the device's own session or local
//!   workspace entry, never in the workspace: no administrator and no
//!   server can set it.
//! - **What is handed over** ([`Notice`]): the declaring plugin's fixed
//!   text in the member's language, the time it is shown, and an id made
//!   of a random token, a digest of which text it is and that same time.
//!   No record id, no name, no address and no status.
//! - **Which** ([`schedule`]): for the member's own records in the next seven
//!   days, the lead time before each; never one whose time to be shown has
//!   passed, since its text would be false; one for records that share a
//!   time; none after the offline lease runs out; at most [`MAX_NOTICES`]
//!   pending, the soonest.
//! - **Times are moments, not clock readings**: a notice is shown a number
//!   of minutes before a moment in time, so neither summer time nor a
//!   phone carried to another time zone makes "in 30 minutes" untrue.
//! - **A notice already shown** stays until its record's time, and goes
//!   before that when the record is no longer one to be reminded of
//!   ([`Notices::shown`]).
//! - **Nothing is held** once the member turned it off, signed out or
//!   closed the workspace, the device was wiped, the lease locked or the
//!   plugin went out of service. The answer then is "none", which the
//!   native plugin reads as "clear what is pending and what is shown".
//!   Until the app knows what is open (a launch behind a locked phone) the
//!   answer is *unknown*, and the plugin leaves the OS as it is.
//! - **Tapping one** tells the shell only its id
//!   ([`ReminderService::tapped`]). The web shell is then told which
//!   object's list to open ([`ReminderService::next_open`]).

use chrono::{DateTime, Utc};
use platform_objects::reminders::{
    reminder_decl, ReminderAnswer, ReminderCandidate, ReminderOffer,
};
use platform_objects::{ObjectError, ObjectService};
use plugin_contract::reminders::LEAD_MINUTES;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The lead times the member picks from, in minutes.
pub const LEAD_OPTIONS: [u16; 5] = LEAD_MINUTES;
/// The most notices pending at once, across every declaration.
pub const MAX_NOTICES: usize = 8;
/// How long before a record's time the member is reminded, in minutes,
/// until they pick another of [`LEAD_MINUTES`].
pub const LEAD_DEFAULT: u16 = 30;
/// How long a tap waits for the web shell to act on it.
pub const TAP_WAIT: Duration = Duration::from_secs(60);
/// How long a burst of changes waits before one refresh answers it.
const SETTLE: Duration = Duration::from_millis(300);
/// How long a page waits to read again what a tap was for, when it could
/// not be read.
const TAP_RETRY: Duration = Duration::from_millis(300);
/// Declarations a member may have on: far more than plugins declare.
const MAX_ON: usize = 16;

/// The lease error a locked replica answers every read with.
const LEASE_EXPIRED: &str = "sync.lease_expired";

/// The member's choice on this device. Never synced, never in a backup.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReminderSettings {
    /// The declarations (`<plugin>:<name>`) the member turned on. None
    /// until they turn one on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<String>,
    /// The lead time the member picked, when it is not the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lead_minutes: Option<u16>,
    /// The language the notices are written in: the one the member reads
    /// the app in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// What this workspace's notices are known by on this device: random,
    /// made when the member turns the first one on and dropped with the
    /// last. It is kept so that a launch still knows the notices the last
    /// one left, and names nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

impl fmt::Debug for ReminderSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReminderSettings")
            .field("on", &self.on)
            .field("lead_minutes", &self.lead())
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl ReminderSettings {
    /// Whether the entry needs keeping: anything but the defaults.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the member turned the declaration `reminder` on.
    pub fn is_on(&self, reminder: &str) -> bool {
        self.on.iter().any(|on| on == reminder)
    }

    /// The settings with the declaration `reminder` turned on or off.
    /// Turning one on past [`Self::holds_more`] changes nothing: ask it
    /// first.
    pub fn turned(mut self, reminder: &str, on: bool) -> Self {
        let was_on = self.is_on(reminder);
        self.on.retain(|known| known != reminder);
        if on && (was_on || self.on.len() < MAX_ON) {
            self.on.push(reminder.to_owned());
            self.on.sort_unstable();
        }
        if self.on.is_empty() {
            self.token = None;
        } else if self.token.is_none() {
            self.token = new_token();
            if self.token.is_none() {
                // Without it no notice could be told from another
                // workspace's, so nothing is turned on.
                self.on.clear();
            }
        }
        self
    }

    /// Whether one more declaration can be turned on.
    pub fn holds_more(&self) -> bool {
        self.on.len() < MAX_ON
    }

    /// How long before a record's time the member is reminded, in minutes.
    pub fn lead(&self) -> u16 {
        self.lead_minutes
            .filter(|minutes| LEAD_MINUTES.contains(minutes))
            .unwrap_or(LEAD_DEFAULT)
    }

    /// The settings with the lead time `minutes`, one of [`LEAD_MINUTES`];
    /// anything else changes nothing.
    pub fn leading(mut self, minutes: u16) -> Self {
        if LEAD_MINUTES.contains(&minutes) {
            self.lead_minutes = (minutes != LEAD_DEFAULT).then_some(minutes);
        }
        self
    }

    /// The token, while anything is on.
    fn reminds(&self) -> Option<&str> {
        self.token.as_deref().filter(|_| !self.on.is_empty())
    }

    fn language(&self) -> &str {
        self.language.as_deref().unwrap_or("en")
    }
}

fn new_token() -> Option<String> {
    use ring::rand::SecureRandom;
    let mut token = [0_u8; 16];
    ring::rand::SystemRandom::new().fill(&mut token).ok()?;
    Some(token.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A notice the OS is asked to show, and all it is handed of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Notice {
    /// `<token>.<words>.<at>`, where `<words>` is a digest of the
    /// declaration the text is of ([`words_mark`]): it says nothing the
    /// notice does not.
    pub id: String,
    /// The declaring plugin's text, in the member's language.
    pub text: String,
    /// When it is shown, in seconds since the Unix epoch.
    pub at: i64,
}

impl fmt::Debug for Notice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Notice")
    }
}

/// Everything the phone holds: the native plugin makes the OS hold exactly
/// these and no other of the app's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notices {
    /// Not shown yet, soonest first: at most [`MAX_NOTICES`].
    pub pending: Vec<Notice>,
    /// The ids of those whose time to be shown has passed and whose
    /// record is still ahead: one the OS shows stays, and none is written.
    pub shown: Vec<String>,
}

/// One notice's time and what it is for, which never leave the shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// When it is shown, in seconds since the Unix epoch.
    pub at: i64,
    /// The declaration: `<plugin>:<name>`.
    pub reminder: String,
    /// The object whose list a tap opens, by API name.
    pub object: String,
}

/// The notices for `candidates` at `now`, soonest first: those not yet
/// shown (at most [`MAX_NOTICES`]), and those that already were, whose
/// record is still ahead. `lease_expires` is when the replica locks, if it
/// ever does.
///
/// A record's time counts to the minute, as every page shows it, so two
/// records shown at the same time of day share one notice: with the words
/// of the first declaration by id. Of those already shown, every
/// declaration with a record still ahead is listed, since the OS may show
/// the words of any of them.
pub fn schedule(
    candidates: &[ReminderCandidate],
    settings: &ReminderSettings,
    now: DateTime<Utc>,
    lease_expires: Option<DateTime<Utc>>,
) -> (Vec<Planned>, Vec<Planned>) {
    let lead = i64::from(settings.lead()) * 60;
    let mut all: Vec<Planned> = candidates
        .iter()
        .filter(|candidate| candidate.before > now && settings.is_on(&candidate.reminder))
        .map(|candidate| Planned {
            at: candidate.before.timestamp().div_euclid(60) * 60 - lead,
            reminder: candidate.reminder.clone(),
            object: candidate.object.clone(),
        })
        .collect();
    all.sort_by(|a, b| (a.at, &a.reminder).cmp(&(b.at, &b.reminder)));
    all.dedup();
    let (shown, mut pending): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|planned| planned.at <= now.timestamp());
    pending.dedup_by_key(|planned| planned.at);
    pending.retain(|planned| lease_expires.is_none_or(|lease| planned.at < lease.timestamp()));
    pending.truncate(MAX_NOTICES);
    (pending, shown)
}

/// What a notice's id says of its words: a digest of the declaration they
/// are of, under the workspace's token. When the record a shared notice was
/// written for goes and another stays, the id differs, so a notice whose
/// words are no longer true is cleared or written anew.
fn words_mark(token: &str, reminder: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, token.as_bytes());
    ring::hmac::sign(&key, reminder.as_bytes()).as_ref()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A declaration, as the settings screen needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReminderOffered {
    /// The declaration: `<plugin>:<name>`.
    pub id: String,
    /// What the member's switch says, in their language.
    pub setting: String,
    /// The whole notice, in their language and with their lead time.
    pub text: String,
    pub enabled: bool,
}

/// Why the member's setting was not changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReminderSettingsError {
    /// No workspace is open to keep the setting with, or not the one the
    /// change was meant for.
    #[error("no workspace is open")]
    NoWorkspace,
    /// The open workspace has no such declaration for this member.
    #[error("the workspace has no such reminder for this member")]
    NotOffered,
    /// The member turned reminders off after asking for this.
    #[error("the setting was changed meanwhile")]
    Changed,
    /// The device could not keep the setting.
    #[error("the setting could not be kept on this device")]
    NotSaved,
    /// The member already has as many on as the device keeps.
    #[error("too many reminders are turned on")]
    TooMany,
}

impl ReminderSettingsError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoWorkspace => "reminders.no_workspace",
            Self::NotOffered => "reminders.not_offered",
            Self::Changed => "reminders.changed",
            Self::NotSaved => "reminders.not_saved",
            Self::TooMany => "reminders.too_many",
        }
    }
}

/// What the last read of the workspace answered.
struct Read {
    candidates: Vec<ReminderCandidate>,
    lease_expires: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct State {
    /// The open workspace's engine, acting as its member.
    engine: Option<ObjectService>,
    /// Whose notices the phone may still hold: the last workspace and
    /// member opened and not closed since, even while none is open.
    holder: Option<(uuid::Uuid, uuid::Uuid)>,
    settings: ReminderSettings,
    offers: Vec<ReminderOffer>,
    /// `None` until the workspace was read, and once it is locked.
    read: Option<Read>,
    /// Counts the changes a read must not outlive: of the workspace, of
    /// its member's access and of the setting. A read begun before one
    /// publishes nothing; the refresh that follows each answers.
    round: u64,
    /// Counts the sessions closed or replaced by another member's: signing
    /// in again as the same member is another session, and a new engine for
    /// the member who stays signed in is not.
    session: u64,
    /// When a notice was last tapped, and its id, until the web shell is
    /// told.
    tapped: Option<(DateTime<Utc>, String)>,
}

impl State {
    /// Whether the notice `id` was made under the settings open now: one of
    /// another workspace, member or time they were on is not.
    fn holds(&self, id: &str) -> bool {
        let token = id.split_once('.').map(|(token, _)| token);
        token.is_some() && self.settings.reminds() == token
    }

    /// The object the notice `id` was for: that of the declaration its
    /// words are of, while the member has it on. `None` for any other
    /// notice, and for one that is not this workspace's.
    fn object_of(&self, id: &str) -> Option<String> {
        if !self.holds(id) {
            return None;
        }
        let mut parts = id.splitn(3, '.');
        let (token, words, _at) = (parts.next()?, parts.next()?, parts.next()?);
        self.offers
            .iter()
            .find(|offer| {
                self.settings.is_on(&offer.reminder) && words_mark(token, &offer.reminder) == words
            })
            .map(|offer| offer.object.clone())
    }
}

/// The clock the service reads, so tests can set the time.
pub type ReminderClock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// What the phone should hold, and which change of it this is.
#[derive(Default)]
struct Published {
    change: u64,
    /// `None` until the app knows what is open.
    notices: Option<Notices>,
}

struct Inner {
    state: Mutex<State>,
    published: tokio::sync::watch::Sender<Published>,
    /// The last change the phone holds, as its native half said.
    handed: tokio::sync::watch::Sender<u64>,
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
    clock: ReminderClock,
    /// The carried plugins' manifests, which declare the reminders and are
    /// the only source of their words.
    plugins: Vec<plugin_contract::Manifest>,
}

/// The shell's reminder service: one for the app's lifetime.
#[derive(Clone)]
pub struct ReminderService(Arc<Inner>);

impl fmt::Debug for ReminderService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ReminderService")
    }
}

impl Default for ReminderService {
    fn default() -> Self {
        Self::new(Arc::new(Utc::now))
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ReminderService {
    /// A service over the plugins the app carries, reading `clock`.
    pub fn new(clock: ReminderClock) -> Self {
        Self::with_plugins(clock, crate::plugins::bundled_manifests())
    }

    /// A service over `plugins`, for tests of other declarations.
    pub fn with_plugins(clock: ReminderClock, plugins: Vec<plugin_contract::Manifest>) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            published: tokio::sync::watch::channel(Published::default()).0,
            handed: tokio::sync::watch::channel(0).0,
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
    /// just changed them. What they changed counts at once, from what was
    /// last read: a reminder turned off is cleared before anything is read
    /// again, even while a slow read is still running.
    pub fn set_settings(&self, settings: ReminderSettings) {
        let now = self.now();
        let mut state = locked(&self.0.state);
        if state.settings != settings {
            state.round += 1;
        }
        state.settings = settings;
        if state.engine.is_some() {
            self.publish_plan(&state, now);
        }
    }

    pub fn settings(&self) -> ReminderSettings {
        locked(&self.0.state).settings.clone()
    }

    /// Whose workspace is open, by workspace, member and session: `None`
    /// while none is. Something asked in one session never counts in the
    /// next, even of the same member.
    pub fn whose(&self) -> Option<(uuid::Uuid, uuid::Uuid, u64)> {
        let state = locked(&self.0.state);
        let (workspace, member) = whose(state.engine.as_ref()?);
        Some((workspace, member, state.session))
    }

    /// A workspace opened: `engine` reads it as its member. The open
    /// workspace also gets a new engine when its member's profile changes:
    /// the phone keeps what it holds until the refresh has read it again
    /// as the member they are now. Another member's or workspace's notices
    /// are cleared at once.
    pub fn opened(&self, engine: ObjectService) {
        {
            let mut state = locked(&self.0.state);
            let before = state.holder.replace(whose(&engine));
            if before != state.holder {
                state.session += 1;
                state.read = None;
                if before.is_some() {
                    self.publish(Notices::default());
                }
            }
            state.engine = Some(engine);
            state.offers.clear();
            state.round += 1;
        }
        self.ask();
        // A tap that came before the workspace opened is read now.
        self.0.taps.notify_waiters();
    }

    /// The workspace closed: the member signed out or closed it, or the
    /// device was wiped. The phone holds nothing from now on.
    pub fn closed(&self) {
        let mut state = locked(&self.0.state);
        *state = State {
            round: state.round + 1,
            session: state.session + 1,
            ..State::default()
        };
        self.publish(Notices::default());
    }

    /// The workspace is no longer open, and nobody closed it: it failed to
    /// open, the app is starting, or the app is quitting with the member
    /// still signed in. Nothing is read; what the phone holds stays as it
    /// is, and is shown with the app closed.
    pub fn detached(&self) {
        let mut state = locked(&self.0.state);
        state.engine = None;
        state.offers.clear();
        state.read = None;
        state.round += 1;
    }

    /// Waits for the engine reads that began before [`Self::closed`]. The
    /// controller calls it before a workspace's files are closed or deleted.
    pub async fn drained(&self) {
        drop(self.0.gate.write().await);
    }

    /// The phone is unlocked and the app knows what it holds: with no
    /// workspace open, the phone holds no notice.
    pub fn settle(&self) {
        let state = locked(&self.0.state);
        if state.engine.is_none() {
            self.publish(Notices::default());
        }
    }

    /// Makes `notices` what the phone holds. Called with the state locked,
    /// so what was made from it is never published after a later close or
    /// turn-off.
    fn publish(&self, notices: Notices) {
        self.0.published.send_if_modified(|current| {
            let changed = current.notices.as_ref() != Some(&notices);
            if changed {
                current.change += 1;
                current.notices = Some(notices);
            }
            changed
        });
    }

    /// Publishes what `state` says the phone holds now. With everything
    /// off that is nothing, whatever was read; with something on and
    /// nothing read yet, what the phone holds is left as it is.
    fn publish_plan(&self, state: &State, now: DateTime<Utc>) {
        let Some(token) = state.settings.reminds() else {
            self.publish(Notices::default());
            return;
        };
        let Some(read) = &state.read else {
            return;
        };
        let plugins = self.manifests();
        let (pending, shown) = schedule(&read.candidates, &state.settings, now, read.lease_expires);
        let id = |planned: &Planned| {
            let words = words_mark(token, &planned.reminder);
            format!("{token}.{words}.{}", planned.at)
        };
        self.publish(Notices {
            pending: pending
                .iter()
                .filter_map(|planned| {
                    Some(Notice {
                        id: id(planned),
                        text: reminder_decl(&plugins, &planned.reminder)?
                            .notice(state.settings.language(), state.settings.lead())?,
                        at: planned.at,
                    })
                })
                .collect(),
            shown: shown.iter().map(id).collect(),
        });
    }

    /// What the phone should hold now: `None` while it is not yet known.
    pub fn notices(&self) -> Option<Notices> {
        self.0.published.borrow().notices.clone()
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

    /// The app came in front of the member, or they changed the setting:
    /// what the phone should hold is read again and handed to it again
    /// even when it is the same, since they may have let the app notify
    /// them, or not, in the phone's own settings meanwhile.
    pub async fn forward(&self) {
        self.refresh().await;
        self.0.published.send_if_modified(|current| {
            let known = current.notices.is_some();
            if known {
                current.change += 1;
            }
            known
        });
    }

    /// Reads, as the member, what the phone should hold now. With no
    /// workspace open the answer is left as it is: [`Self::closed`] and
    /// [`Self::settle`] make it "nothing". A locked lease makes it
    /// nothing; any other failure (the phone locked the workspace's file)
    /// leaves it. Answers whether what was read counted: `false` when it
    /// failed, or was overtaken by a change.
    pub async fn refresh(&self) -> bool {
        let _reading = self.0.gate.read().await;
        // Held until this refresh has published: see `Inner::order`.
        let _ordered = self.0.order.lock().await;
        let (engine, round) = {
            let state = locked(&self.0.state);
            let Some(engine) = state.engine.clone() else {
                return false;
            };
            // Off: nothing is held, whatever can or cannot be read. The
            // read below then only says what there is to turn on.
            if state.settings.reminds().is_none() {
                self.publish(Notices::default());
            }
            (engine, state.round)
        };
        let read = self.read(&engine).await;
        let now = self.now();
        let mut state = locked(&self.0.state);
        // The workspace, its member's access or the setting changed while
        // this read: the refresh after that change answers.
        if state.round != round {
            return false;
        }
        match read {
            Ok((answer, lease_expires)) => {
                state.offers = answer.offers;
                state.read = Some(Read {
                    candidates: answer.candidates,
                    lease_expires,
                });
                self.publish_plan(&state, now);
                true
            }
            Err(ObjectError::Conflict(LEASE_EXPIRED)) => {
                state.read = None;
                self.publish(Notices::default());
                true
            }
            Err(error) => {
                tracing::debug!(%error, "the reminders were not refreshed");
                false
            }
        }
    }

    /// The member's records ahead, and when the workspace's lease runs out.
    async fn read(
        &self,
        engine: &ObjectService,
    ) -> Result<(ReminderAnswer, Option<DateTime<Utc>>), ObjectError> {
        // A standalone workspace has no lease and never locks.
        let lease_expires = match engine.lease().await {
            Ok(lease) if lease.locked => return Err(ObjectError::Conflict(LEASE_EXPIRED)),
            Ok(lease) => lease.expires_at,
            Err(ObjectError::PermissionDenied) => None,
            Err(error) => return Err(error),
        };
        let answer = engine
            .reminder_candidates(&self.manifests(), self.now())
            .await?;
        Ok((answer, lease_expires))
    }

    /// The declarations the open workspace has for this member, worded in
    /// `language`, or in the member's own when none is given.
    pub fn offered(&self, language: Option<&str>) -> Vec<ReminderOffered> {
        let state = locked(&self.0.state);
        if state.engine.is_none() {
            return Vec::new();
        }
        let language = language.unwrap_or_else(|| state.settings.language());
        let plugins = self.manifests();
        state
            .offers
            .iter()
            .filter_map(|offer| {
                let decl = reminder_decl(&plugins, &offer.reminder)?;
                Some(ReminderOffered {
                    id: offer.reminder.clone(),
                    setting: plugin_contract::arrival::text_in(&decl.setting, language).to_owned(),
                    text: decl.notice(language, state.settings.lead())?,
                    enabled: state.settings.is_on(&offer.reminder),
                })
            })
            .collect()
    }

    /// Whether the open workspace has the declaration `reminder` for this
    /// member, as last read.
    pub fn offers(&self, reminder: &str) -> bool {
        let state = locked(&self.0.state);
        state.engine.is_some() && state.offers.iter().any(|offer| offer.reminder == reminder)
    }

    /// Waits until the phone holds what was last published, up to
    /// `within`: an app the OS woke in the background is stopped again as
    /// soon as it says it is done. With no native half there is nobody to
    /// wait for.
    pub async fn handed(&self, within: Duration) {
        if self.0.published.receiver_count() == 0 {
            return;
        }
        let change = {
            let published = self.0.published.borrow();
            if published.notices.is_none() {
                return;
            }
            published.change
        };
        let mut handed = self.0.handed.subscribe();
        let _ = tokio::time::timeout(within, handed.wait_for(|held| *held >= change)).await;
    }

    /// The native plugin reports that the member tapped the notice `id`.
    /// Nothing is read or written here: the tap waits for the web shell.
    pub fn tapped(&self, id: &str) {
        locked(&self.0.state).tapped = Some((self.now(), id.to_owned()));
        self.0.taps.notify_waiters();
    }

    /// The object whose list the web shell opens after a tap, waiting up
    /// to `wait` for one, by API name. A tap with no workspace open waits
    /// for one; a tap older than [`TAP_WAIT`] opens nothing. When what it
    /// was for cannot be read yet, it is read again until `wait` is over,
    /// and the tap is kept for the next request.
    ///
    /// One page asks at a time. A reload leaves the page's request waiting
    /// with nobody to hear its answer, so the newest request is the one
    /// answered: an older one answers `None` at once and leaves the tap.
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
            let (tapped, round) = {
                let state = locked(&self.0.state);
                if replaced() {
                    return None;
                }
                let tapped = state.engine.as_ref().and(state.tapped.clone());
                (tapped, state.round)
            };
            let Some(tap) = tapped else {
                if tokio::time::timeout_at(deadline, notified).await.is_err() {
                    return None;
                }
                continue;
            };
            let waited = (self.now() - tap.0).to_std().unwrap_or_default();
            let fresh = waited <= TAP_WAIT;
            let read = fresh && self.refresh().await;
            // Taken only now: a page that replaced this one meanwhile
            // finds the tap still there.
            {
                let mut state = locked(&self.0.state);
                if replaced() {
                    return None;
                }
                if state.tapped.as_ref() != Some(&tap) {
                    continue;
                }
                let object = fresh.then(|| state.object_of(&tap.1)).flatten();
                // Not found among what was read since the last change: it
                // is nobody's. Otherwise that is not yet known.
                let known = !fresh || !state.holds(&tap.1) || (read && state.round == round);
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

/// The workspace and the member `engine` reads as.
fn whose(engine: &ObjectService) -> (uuid::Uuid, uuid::Uuid) {
    let caller = engine.caller();
    (caller.tenant_id(), caller.user_id())
}

/// What a native plugin holding `device.notices` reaches: which notices
/// the OS should hold, and a way to say one was tapped. It reads no record
/// and learns no name.
#[derive(Debug)]
pub struct ReminderHandle {
    service: ReminderService,
    published: tokio::sync::watch::Receiver<Published>,
}

impl fmt::Debug for Published {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Published")
    }
}

/// The app is closing: what to hold has no more changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemindersEnded;

/// What the OS should hold, and the change to say it holds
/// ([`ReminderHandle::holds`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handed {
    pub change: u64,
    pub notices: Notices,
}

impl ReminderHandle {
    pub(crate) fn new(service: ReminderService) -> Self {
        let mut published = service.0.published.subscribe();
        // What it is now is the plugin's first change.
        published.mark_changed();
        Self { service, published }
    }

    /// What the OS should hold once it is known, then each time it changes
    /// and each time the app comes in front.
    pub async fn changed(&mut self) -> Result<Handed, RemindersEnded> {
        loop {
            self.published.changed().await.map_err(|_| RemindersEnded)?;
            let published = self.published.borrow_and_update();
            if let Some(notices) = published.notices.clone() {
                return Ok(Handed {
                    change: published.change,
                    notices,
                });
            }
        }
    }

    /// The OS holds what was handed as `change`.
    pub fn holds(&self, change: u64) {
        self.service.0.handed.send_if_modified(|held| {
            let newer = change > *held;
            if newer {
                *held = change;
            }
            newer
        });
    }

    /// Asks for what the OS should hold to be read again soon: with the
    /// app open and nothing changing, time alone moves it on.
    pub fn renew(&self) {
        self.service.ask();
    }

    /// The member tapped the notice `id`.
    pub fn tapped(&self, id: &str) {
        self.service.tapped(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const TASK: &str = "example.work:next_task";
    const CALL: &str = "example.work:next_call";

    fn at(hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 5, 4, hour, minute, second)
            .single()
            .expect("time")
    }

    fn candidate(reminder: &str, before: DateTime<Utc>) -> ReminderCandidate {
        ReminderCandidate {
            reminder: reminder.to_owned(),
            object: format!("{reminder}_object"),
            before,
        }
    }

    fn on() -> ReminderSettings {
        ReminderSettings::default().turned(TASK, true)
    }

    fn times(planned: &[Planned]) -> Vec<DateTime<Utc>> {
        planned
            .iter()
            .map(|planned| DateTime::from_timestamp(planned.at, 0).expect("time"))
            .collect()
    }

    #[test]
    fn a_notice_is_the_lead_before_and_never_once_that_has_passed() {
        let now = at(9, 0, 0);
        let candidates = [
            candidate(TASK, at(9, 10, 0)),
            // Its notice would be shown this very second: too late.
            candidate(TASK, at(9, 30, 0)),
            candidate(TASK, at(9, 31, 0)),
            candidate(TASK, at(12, 0, 0)),
        ];
        let (pending, shown) = schedule(&candidates, &on(), now, None);
        assert_eq!(times(&pending), [at(9, 1, 0), at(11, 30, 0)]);
        assert_eq!(times(&shown), [at(8, 40, 0), at(9, 0, 0)]);
        // A shorter lead: the one at 9:30 is ahead again.
        let (pending, shown) = schedule(&candidates, &on().leading(15), now, None);
        assert_eq!(times(&pending), [at(9, 15, 0), at(9, 16, 0), at(11, 45, 0)]);
        assert_eq!(times(&shown), [at(8, 55, 0)]);
        // Once a record's own time has come, nothing of it is kept.
        let (pending, shown) = schedule(&candidates, &on(), at(9, 30, 0), None);
        assert_eq!(times(&pending), [at(11, 30, 0)]);
        assert_eq!(times(&shown), [at(9, 1, 0)]);
        // Off: nothing, whatever is ahead.
        let off = ReminderSettings::default();
        assert_eq!(schedule(&candidates, &off, now, None), (vec![], vec![]));
    }

    #[test]
    fn records_at_one_time_share_a_notice_and_eight_are_pending_at_most() {
        let now = at(6, 0, 0);
        let settings = on().turned(CALL, true);
        // The same minute, in two declarations and with other seconds.
        let shared = [
            candidate(TASK, at(9, 0, 40)),
            candidate(CALL, at(9, 0, 0)),
            candidate(TASK, at(9, 0, 0)),
        ];
        let (pending, _) = schedule(&shared, &settings, now, None);
        assert_eq!(times(&pending), [at(8, 30, 0)]);
        assert_eq!(pending[0].reminder, CALL, "the same one every time");
        // Once shown, the phone may show either's words: each is listed once.
        let (_, shown) = schedule(&shared, &settings, at(8, 40, 0), None);
        let words: Vec<_> = shown.iter().map(|one| one.reminder.as_str()).collect();
        assert_eq!(words, [CALL, TASK]);
        // Two for each of twelve hours, given in any order: the cap counts
        // notices, not records, across the declarations.
        let mut many: Vec<_> = (8..20)
            .rev()
            .flat_map(|hour| {
                [
                    candidate(TASK, at(hour, 0, 0)),
                    candidate(CALL, at(hour, 0, 0)),
                ]
            })
            .collect();
        many.push(candidate(CALL, at(7, 0, 0)));
        let (pending, _) = schedule(&many, &settings, now, None);
        assert_eq!(pending.len(), MAX_NOTICES);
        assert_eq!(times(&pending)[0], at(6, 30, 0));
        assert_eq!(times(&pending)[7], at(13, 30, 0));
    }

    #[test]
    fn no_notice_is_shown_once_the_lease_has_run_out() {
        let now = at(6, 0, 0);
        let candidates = [
            candidate(TASK, at(9, 0, 0)),
            candidate(TASK, at(10, 0, 0)),
            candidate(TASK, at(11, 0, 0)),
        ];
        let (pending, _) = schedule(&candidates, &on(), now, Some(at(9, 30, 0)));
        assert_eq!(times(&pending), [at(8, 30, 0)]);
        let (pending, _) = schedule(&candidates, &on(), now, Some(at(9, 30, 1)));
        assert_eq!(times(&pending), [at(8, 30, 0), at(9, 30, 0)]);
    }

    /// Clocks go back an hour in Lisbon at 01:00 UTC on 25 October 2026,
    /// and forward at 01:00 UTC on 29 March. A record a quarter of an hour
    /// after either is given a notice thirty real minutes before, whatever
    /// the clock on the wall reads. This is the moment handed over; that
    /// iOS shows the notice at it is checked on an iPhone.
    #[test]
    fn the_lead_is_counted_in_real_minutes_across_a_change_of_the_clocks() {
        for (record, notice) in [
            ("2026-10-25T01:15:00+00:00", "2026-10-25T01:45:00+01:00"),
            ("2026-03-29T02:15:00+01:00", "2026-03-29T00:45:00+00:00"),
        ] {
            let time = |text: &str| {
                DateTime::parse_from_rfc3339(text)
                    .expect("time")
                    .with_timezone(&Utc)
            };
            let before = time(record);
            let (pending, _) = schedule(
                &[candidate(TASK, before)],
                &on(),
                before - chrono::Duration::days(3),
                None,
            );
            assert_eq!(times(&pending), [time(notice)]);
            assert_eq!(before.timestamp() - pending[0].at, 30 * 60);
        }
    }

    #[test]
    fn the_setting_keeps_each_once_with_a_token_only_while_something_is_on() {
        let settings = ReminderSettings::default()
            .turned("b:two", true)
            .turned("a:one", true)
            .turned("b:two", true);
        assert_eq!(settings.on, ["a:one", "b:two"]);
        let token = settings.token.clone().expect("token");
        assert_eq!(token.len(), 32);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!format!("{settings:?}").contains(&token));
        // It stays while one is on, and goes with the last.
        let one = settings.turned("a:one", false);
        assert_eq!(one.token.as_ref(), Some(&token));
        let off = one.turned("b:two", false);
        assert!(off.is_default(), "{off:?}");
        assert_ne!(off.turned("b:two", true).token, Some(token));
        // A session saved before the setting existed starts with it off.
        let saved: ReminderSettings = serde_json::from_str("{}").expect("settings");
        assert!(saved.is_default());
    }

    #[test]
    fn the_lead_is_thirty_minutes_or_one_of_those_offered() {
        let settings = ReminderSettings::default();
        assert_eq!(settings.lead(), 30);
        for minutes in LEAD_MINUTES {
            assert_eq!(settings.clone().leading(minutes).lead(), minutes);
        }
        assert_eq!(settings.clone().leading(45).leading(20).lead(), 45);
        assert!(settings.leading(45).leading(30).is_default());
        let odd: ReminderSettings =
            serde_json::from_str(r#"{"lead_minutes": 7}"#).expect("settings");
        assert_eq!(odd.lead(), 30);
    }
}
