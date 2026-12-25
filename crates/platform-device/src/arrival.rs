//! The arrival prompt (ADR 0041 §13): when the member arrives at an address
//! on today's schedule, the phone asks whether they are starting there.
//! Arriving is never taken to mean starting: nothing here writes a record,
//! and nothing here knows where the phone is.
//!
//! The shell's side is this service. It decides **which circles the phone
//! watches**, from what the open workspace's plugins declare
//! (`[[arrival_prompts]]`) and what the engine answers as the member
//! ([`ObjectService::arrival_candidates`]); a native plugin holding
//! `device.arrival` ([`crate::capabilities`]) hands them to the OS and
//! reports back only "the phone entered circle *token*" or "the member
//! answered the prompt for *token*". The service then says which records
//! that token stands for now, read again as the member, and the web shell
//! asks the member and runs the ordinary quick action.
//!
//! - **Off until the member turns it on**, per device ([`ArrivalSettings`]),
//!   kept with the device's own session or local workspace entry, never in
//!   the workspace: no administrator and no server can set it.
//! - **What is watched** ([`plan`]): the candidates whose window, from an
//!   hour before their start to their end, is not over; in order of start;
//!   those at one place with overlapping windows share a circle; at most
//!   [`MAX_CIRCLES`] circles, the earliest first. A circle is useless once
//!   its window ends, and never outlives the offline lease.
//! - **An address without coordinates** is where the device's own lookup
//!   says ([`crate::positions`]), but only where that is the address's own
//!   door. A position somewhere along its street may be further from the
//!   door than any circle reaches, so nothing is watched there.
//! - **What a circle carries**: an opaque token, a centre, a radius and its
//!   window. The token is a keyed digest made on the device, so it names no
//!   record to anyone who reads it, and it stays the same across launches,
//!   so a prompt answered after the app was closed still finds its records.
//! - **When nothing is watched**: the member turned it off, signed out or
//!   closed the workspace, the device was wiped, or the lease locked
//!   ([`ArrivalService::closed`], [`ArrivalService::refresh`]). The watch
//!   list then is empty, which the native plugin reads as "remove every
//!   circle". Until the app knows what is open (a launch behind a locked
//!   phone) the list is *unknown*, and the plugin leaves the OS as it is.
//! - **A stale answer does nothing**: a token that no longer stands for a
//!   record the action would run on resolves to no record.
//! - **Asked once**: a place the member was asked about, whatever they
//!   answered, is not asked about again until they have left it and come
//!   back after its first record's start. The native plugin owns that
//!   memory and keeps it across a restart of the app ([`AskedPlaces`]),
//!   where it can read it when the OS reports an entry or a leave behind
//!   a locked phone. The watch list is what makes it forget: it holds only
//!   the places still watched, so everything that empties the list empties
//!   it. The service keeps a guard of its own for one run of the app, in
//!   memory only, so an entry reported twice is asked once; after a
//!   restart it remembers nothing and takes the plugin's word.

use crate::positions::{Known, PositionService, Wanted};
use chrono::{DateTime, Duration as Span, Utc};
use platform_objects::arrival_prompts::{arrival_texts, ArrivalCandidate};
use platform_objects::{ObjectError, ObjectService};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The radius of a circle unless the member chose another, in metres.
pub const RADIUS_DEFAULT_M: u16 = 150;
/// The smallest and the largest radius the member may choose, in metres.
pub const RADIUS_MIN_M: u16 = 50;
pub const RADIUS_MAX_M: u16 = 500;
/// The most circles watched at once: what iOS lets one app monitor.
pub const MAX_CIRCLES: usize = 20;
/// How long before its start a record is asked about.
pub const LEAD_MINUTES: i64 = 60;
/// How long after its start a record with no end is asked about.
pub const OPEN_ENDED_MINUTES: i64 = 120;
/// Records no further apart than this, in metres, are at one place.
pub const SAME_PLACE_M: f64 = 30.0;
/// How long an answer given on the lock screen waits for the app to show.
pub const ANSWER_WAIT: Duration = Duration::from_secs(5 * 60);
/// Prompts kept for the web shell to read.
const PROMPTS_MAX: usize = 8;
/// How long a burst of changes waits before one refresh answers it.
const SETTLE: Duration = Duration::from_millis(300);

/// The lease error a locked replica answers every read with.
const LEASE_EXPIRED: &str = "sync.lease_expired";

/// `radius_m` within what the member may choose.
pub fn clamp_radius(radius_m: i64) -> u16 {
    // Within the limits, so the conversion cannot fail.
    u16::try_from(radius_m.clamp(i64::from(RADIUS_MIN_M), i64::from(RADIUS_MAX_M)))
        .unwrap_or(RADIUS_DEFAULT_M)
}

fn default_radius() -> u16 {
    RADIUS_DEFAULT_M
}

/// The member's choice on this device. Never synced, never in a backup.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArrivalSettings {
    /// Whether the phone asks on arriving. Off until the member turns it on.
    #[serde(default)]
    pub on: bool,
    #[serde(default = "default_radius")]
    pub radius_m: u16,
    /// The language the lock screen's question is written in: the one the
    /// member reads the app in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// The device's own key for circle tokens, made when the member turns
    /// the prompt on and dropped when they turn it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl Default for ArrivalSettings {
    fn default() -> Self {
        Self {
            on: false,
            radius_m: RADIUS_DEFAULT_M,
            language: None,
            key: None,
        }
    }
}

impl fmt::Debug for ArrivalSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArrivalSettings")
            .field("on", &self.on)
            .field("radius_m", &self.radius_m)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl ArrivalSettings {
    /// Whether anything is watched: turned on, with a key for the tokens.
    fn asks(&self) -> bool {
        self.on && self.key.is_some()
    }

    /// Whether the entry needs keeping: anything but the defaults.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The settings with the prompt turned on or off. Turning it on makes
    /// the token key; turning it off drops it, so the next circles cannot
    /// be tied to the last ones.
    pub fn turned(mut self, on: bool) -> Self {
        self.on = on;
        self.key = match (on, self.key.take()) {
            (true, Some(key)) => Some(key),
            (true, None) => new_key(),
            (false, _) => None,
        };
        // Without a key there are no tokens, so nothing could be watched.
        self.on = self.on && self.key.is_some();
        self
    }

    fn language(&self) -> &str {
        self.language.as_deref().unwrap_or("en")
    }
}

/// `value` when it is a short language tag, as the web shell names its
/// catalogues: letters, digits and hyphens.
pub fn language_tag(value: &str) -> Option<String> {
    let fits = (2..=35).contains(&value.len())
        && value
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()));
    fits.then(|| value.to_owned())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn new_key() -> Option<String> {
    use ring::rand::SecureRandom;
    let mut key = [0_u8; 32];
    ring::rand::SystemRandom::new().fill(&mut key).ok()?;
    Some(hex(&key))
}

/// One circle the OS watches. The token says nothing about what it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct Circle {
    pub token: String,
    pub latitude: f64,
    pub longitude: f64,
    pub radius_m: u16,
    /// Seconds since the Unix epoch: an entry before this is ignored.
    pub not_before: i64,
    /// Seconds since the Unix epoch: an entry after this is ignored.
    pub not_after: i64,
    /// Seconds since the Unix epoch: the start of the earliest record here.
    /// A place asked about once is asked about again only on an entry
    /// after this, once the member has left it.
    pub starts: i64,
    /// Which of [`Watch::prompts`] words its question.
    pub prompt: usize,
}

/// The wording of one prompt, in the member's language, as the lock screen
/// shows it. It names no record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptText {
    pub question: String,
    pub accept: String,
    pub decline: String,
}

/// Everything the phone watches: the native plugin makes the OS hold
/// exactly these circles and no other.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Watch {
    pub circles: Vec<Circle>,
    pub prompts: Vec<PromptText>,
}

/// A circle with the records it stands for, which never leave the shell.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub circle: Circle,
    /// The declaring prompt: `<plugin>:<name>`.
    pub prompt: String,
    pub records: Vec<ArrivalCandidate>,
}

/// The window a candidate is asked about in: from an hour before its start
/// to its end, or two hours after its start when it has none.
pub fn window(candidate: &ArrivalCandidate) -> (DateTime<Utc>, DateTime<Utc>) {
    window_of(candidate.starts, candidate.ends)
}

fn window_of(starts: DateTime<Utc>, ends: Option<DateTime<Utc>>) -> (DateTime<Utc>, DateTime<Utc>) {
    let ends = ends
        .filter(|ends| *ends > starts)
        .unwrap_or(starts + Span::minutes(OPEN_ENDED_MINUTES));
    (starts - Span::minutes(LEAD_MINUTES), ends)
}

/// The distance between two points, in metres.
pub fn metres_between(a: (f64, f64), b: (f64, f64)) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_008.8;
    let (lat_a, lat_b) = (a.0.to_radians(), b.0.to_radians());
    let half_lat = ((b.0 - a.0).to_radians() / 2.0).sin();
    let half_lon = ((b.1 - a.1).to_radians() / 2.0).sin();
    let h = half_lat * half_lat + lat_a.cos() * lat_b.cos() * half_lon * half_lon;
    2.0 * EARTH_RADIUS_M * h.sqrt().min(1.0).asin()
}

/// The token of the circle that `first`, the earliest record at a place,
/// opens: a keyed digest, so it names nothing, and the same every time.
pub fn token(key: &str, prompt: &str, first: &ArrivalCandidate) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_bytes());
    let mut context = ring::hmac::Context::with_key(&key);
    for part in ["device.arrival", prompt, &first.object, &first.record] {
        context.update(part.as_bytes());
        context.update(&[0]);
    }
    hex(&context.sign().as_ref()[..16])
}

/// The circles to watch at `now`, earliest first, with their records.
/// `lease_expires` is when the replica locks, if it ever does.
pub fn plan(
    candidates: &[ArrivalCandidate],
    now: DateTime<Utc>,
    radius_m: u16,
    lease_expires: Option<DateTime<Utc>>,
    key: &str,
) -> Vec<Place> {
    let mut ordered: Vec<&ArrivalCandidate> = candidates.iter().collect();
    ordered.sort_by(|a, b| (a.starts, &a.record).cmp(&(b.starts, &b.record)));
    let radius_m = clamp_radius(i64::from(radius_m));
    let mut places: Vec<Place> = Vec::new();
    let mut prompts: Vec<&str> = Vec::new();
    for candidate in ordered {
        let (opens, closes) = window(candidate);
        let closes = lease_expires.map_or(closes, |lease| closes.min(lease));
        if closes <= now || closes <= opens {
            continue;
        }
        let (not_before, not_after) = (opens.timestamp(), closes.timestamp());
        let spot = (candidate.latitude, candidate.longitude);
        let shared = places.iter_mut().find(|place| {
            place.prompt == candidate.prompt
                && not_before <= place.circle.not_after
                && metres_between((place.circle.latitude, place.circle.longitude), spot)
                    <= SAME_PLACE_M
        });
        if let Some(place) = shared {
            place.circle.not_before = place.circle.not_before.min(not_before);
            place.circle.not_after = place.circle.not_after.max(not_after);
            place.records.push(candidate.clone());
            continue;
        }
        if places.len() == MAX_CIRCLES {
            // Later records at a place already watched still join it.
            continue;
        }
        let prompt = match prompts.iter().position(|id| *id == candidate.prompt) {
            Some(index) => index,
            None => {
                prompts.push(&candidate.prompt);
                prompts.len() - 1
            }
        };
        places.push(Place {
            circle: Circle {
                token: token(key, &candidate.prompt, candidate),
                latitude: candidate.latitude,
                longitude: candidate.longitude,
                radius_m,
                not_before,
                not_after,
                // The candidates are in order of start.
                starts: candidate.starts.timestamp(),
                prompt,
            },
            prompt: candidate.prompt.clone(),
            records: vec![candidate.clone()],
        });
    }
    places
}

/// The records of `place` due at `now`: those whose own window holds it.
pub fn due(place: &Place, now: DateTime<Utc>) -> Vec<ArrivalCandidate> {
    let lease = DateTime::from_timestamp(place.circle.not_after, 0);
    place
        .records
        .iter()
        .filter(|record| {
            let (opens, closes) = window(record);
            let closes = lease.map_or(closes, |lease| closes.min(lease));
            opens <= now && now <= closes
        })
        .cloned()
        .collect()
}

/// Whether a place already asked about is asked about again on this
/// entry: only once the member has left it, and only after the start of
/// its first record (`starts`, seconds since the Unix epoch). A place no
/// longer watched has no start, and nothing to ask about either way.
pub fn asks_again(left: bool, starts: Option<i64>, now: i64) -> bool {
    left && starts.is_none_or(|starts| now >= starts)
}

/// The least time between two questions about one place, in seconds.
pub const ASK_AGAIN_AFTER_SECONDS: i64 = 5 * 60;
/// The most places a native half remembers at once: iOS's circles twice
/// over, since a list about to be replaced may still be remembered.
pub const ASKED_PLACES_MAX: usize = 2 * MAX_CIRCLES;

/// One place the member was asked about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskedPlace {
    /// Whether the phone has left the circle since.
    left: bool,
    /// Seconds since the Unix epoch: the end of the circle's window, as its
    /// identifier already carries it. The place is forgotten after it.
    until: i64,
    /// When it was asked about, for the spacing of two questions. Never
    /// stored: a time written beside a place's token would say when the
    /// phone was there.
    #[serde(skip)]
    at: Option<i64>,
}

/// What a native half holding `device.arrival` remembers of the places it
/// asked about, and the rule it follows with it. The native half owns this
/// memory and keeps it itself, because it must read and change it when the
/// OS wakes the app behind a locked phone, where the shell can read
/// nothing of its own: an entry there has to be answered, and a leave
/// recorded, at once. The native half does not call this code: it follows
/// the rule in its own language, and the rule is written and tested here,
/// against a table of cases (`tests/asked_places.json`) that a test of
/// the native half can run too.
///
/// What is kept, as [`Self::to_stored`] writes it, is for each place asked
/// about and still watched: its circle's token, whether the phone has left
/// since, and the end of the circle's window. No position, no record, no
/// name, and no time of arriving or leaving in what is written. Where it
/// is a file, the file's own times are a different matter: a native half
/// sets the ones it can to a fixed date, but the time the file system
/// records for the last change to it cannot be set, and says when the
/// phone last entered or left one of the watched places.
///
/// - Kept across a restart of the app; a launch removes only the places
///   whose window is over ([`Self::expire`]).
/// - Made to hold only what is watched each time the app says what that is
///   ([`Self::watched`]): an empty list forgets everything, which is how
///   signing out, a wipe, a locked lease, turning the prompt off, a
///   disabled plugin and a closed or deleted workspace forget it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AskedPlaces(BTreeMap<String, AskedPlace>);

impl AskedPlaces {
    /// The memory as it was kept. Bytes that are not one read as nothing
    /// remembered.
    pub fn stored(bytes: &[u8]) -> Self {
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    /// The memory as it is kept: `{"<token>":{"left":false,"until":0}}`.
    pub fn to_stored(&self) -> Vec<u8> {
        // Built as a value, which is written without a way to fail.
        let places: serde_json::Map<String, serde_json::Value> = self
            .0
            .iter()
            .map(|(token, place)| {
                let place = serde_json::json!({"left": place.left, "until": place.until});
                (token.clone(), place)
            })
            .collect();
        serde_json::Value::Object(places).to_string().into_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether the place of `token` was asked about and the phone has not
    /// left it since: the phone was inside its circle when last known.
    pub fn inside(&self, token: &str) -> bool {
        self.0.get(token).is_some_and(|place| !place.left)
    }

    /// The phone entered `circle` at `now` (seconds since the Unix epoch).
    /// Answers whether the member is asked, and remembers that they were:
    /// inside the circle's window, the first time, or once the phone has
    /// left and come back after the circle's start, and not within
    /// [`ASK_AGAIN_AFTER_SECONDS`] of the last question this launch.
    pub fn enters(&mut self, circle: &Circle, now: i64) -> bool {
        if now < circle.not_before || now > circle.not_after {
            return false;
        }
        self.expire(now);
        if let Some(place) = self.0.get(&circle.token) {
            let spaced = place
                .at
                .is_none_or(|at| now - at >= ASK_AGAIN_AFTER_SECONDS);
            if !(spaced && asks_again(place.left, Some(circle.starts), now)) {
                return false;
            }
        }
        while self.0.len() >= ASKED_PLACES_MAX && !self.0.contains_key(&circle.token) {
            // The place whose window ends first goes.
            let Some(first) = self
                .0
                .iter()
                .min_by_key(|(_, place)| place.until)
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            self.0.remove(&first);
        }
        self.0.insert(
            circle.token.clone(),
            AskedPlace {
                left: false,
                until: circle.not_after,
                at: Some(now),
            },
        );
        true
    }

    /// The question for `token` could not be put to the member after all
    /// (its words could not be read, or the OS refused to show it): the
    /// place reads as never asked about.
    pub fn not_asked(&mut self, token: &str) {
        self.0.remove(token);
    }

    /// The places asked about that the phone is not known to have left.
    /// The OS does not always report a leave, so a native half asks it
    /// which side of each of these circles the phone is on, at each launch
    /// and each time the app says what is watched, and takes "outside" as
    /// a leave ([`Self::leaves`]).
    pub fn unsure(&self) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(_, place)| !place.left)
            .map(|(token, _)| token.as_str())
            .collect()
    }

    /// The phone left the circle `token`, or the OS answered that it is
    /// outside it. Answers whether anything changed: only a place asked
    /// about remembers it, and only once.
    pub fn leaves(&mut self, token: &str) -> bool {
        match self.0.get_mut(token) {
            Some(place) if !place.left => {
                place.left = true;
                true
            }
            _ => false,
        }
    }

    /// The app said what is watched: a place no longer watched is
    /// forgotten, and the others end with their circle's window as it is
    /// now.
    pub fn watched(&mut self, circles: &[Circle]) {
        self.0.retain(|token, place| {
            let Some(circle) = circles.iter().find(|circle| circle.token == *token) else {
                return false;
            };
            place.until = circle.not_after;
            true
        });
    }

    /// Forgets the places whose window was over at `now`. It needs no list
    /// from the app, so a native half runs it at every launch.
    pub fn expire(&mut self, now: i64) {
        self.0.retain(|_, place| place.until >= now);
    }
}

/// A record the member is asked about, as the web shell needs it to ask
/// and to run the action through the ordinary quick-action route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PromptRecord {
    pub object: String,
    pub id: String,
    pub name: String,
    pub action: String,
    pub version: i64,
}

/// A question for the member, once the phone is unlocked and the app is
/// in front of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prompt {
    /// The member already answered the lock screen's question with the
    /// prompt's action; otherwise the app asks.
    pub accepted: bool,
    /// What is asked when several records are due here.
    pub question_here: String,
    pub accept: String,
    pub decline: String,
    /// The records due at the place now; none when what the prompt was
    /// for has since been done, cancelled or moved.
    pub records: Vec<PromptRecord>,
}

/// What the settings screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ArrivalStatus {
    /// Whether the open workspace has a prompt this member can be asked.
    pub offered: bool,
    pub enabled: bool,
    pub radius_m: u16,
    /// How many circles the phone watches now.
    pub watched: usize,
}

struct Pending {
    token: String,
    accepted: bool,
    at: DateTime<Utc>,
}

/// A place the member was asked about, for this run of the app only: what
/// outlasts it is the native plugin's ([`AskedPlaces`]).
struct Asked {
    at: DateTime<Utc>,
    /// Whether the phone has left the circle since.
    left: bool,
}

/// How long a place asked about is remembered: the rest of its day.
const ASKED_FOR_HOURS: i64 = 24;

/// Why the member's setting was not changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArrivalSettingsError {
    /// No workspace is open to keep the setting with.
    #[error("no workspace is open")]
    NoWorkspace,
    /// The device could not keep the setting.
    #[error("the setting could not be kept on this device")]
    NotSaved,
}

impl ArrivalSettingsError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoWorkspace => "arrival.no_workspace",
            Self::NotSaved => "arrival.not_saved",
        }
    }
}

#[derive(Default)]
struct State {
    /// The open workspace's engine, acting as its member.
    engine: Option<ObjectService>,
    /// Counts the sessions closed: signing in again as the same member is
    /// another session, and a new engine for the member who stays signed in
    /// is not.
    session: u64,
    settings: ArrivalSettings,
    places: Vec<Place>,
    /// Whether the open workspace has a prompt for this member.
    offered: bool,
    pending: VecDeque<Pending>,
    /// The places already asked about, by token. Never stored.
    asked: HashMap<String, Asked>,
}

/// The clock the service reads, so tests can set the time of day.
pub type ArrivalClock = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    /// `None` until the app knows what is open; then exactly what the OS
    /// should hold.
    watch: tokio::sync::watch::Sender<Option<Watch>>,
    /// Reads of the engine hold it; closing a workspace waits for them, so
    /// none touches the workspace's files after they are closed or deleted.
    gate: tokio::sync::RwLock<()>,
    /// One refresh at a time, from its read to what it publishes: a read
    /// that began before a change, or before the member turned the prompt
    /// off, never publishes after one that began after it.
    order: tokio::sync::Mutex<()>,
    asked: AtomicBool,
    prompted: tokio::sync::Notify,
    clock: ArrivalClock,
    /// The carried plugins' manifests, which declare the prompts.
    plugins: Vec<plugin_contract::Manifest>,
    /// Where addresses without coordinates are.
    positions: std::sync::OnceLock<PositionService>,
}

/// The shell's arrival service: one for the app's lifetime.
#[derive(Clone)]
pub struct ArrivalService(Arc<Inner>);

impl fmt::Debug for ArrivalService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ArrivalService")
    }
}

impl Default for ArrivalService {
    fn default() -> Self {
        Self::new(Arc::new(Utc::now))
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl ArrivalService {
    /// A service over the plugins the app carries, reading `clock`.
    pub fn new(clock: ArrivalClock) -> Self {
        Self::with_plugins(clock, crate::plugins::bundled_manifests())
    }

    /// A service over `plugins`, for tests of other declarations.
    pub fn with_plugins(clock: ArrivalClock, plugins: Vec<plugin_contract::Manifest>) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State::default()),
            watch: tokio::sync::watch::channel(None).0,
            gate: tokio::sync::RwLock::new(()),
            order: tokio::sync::Mutex::new(()),
            asked: AtomicBool::new(false),
            prompted: tokio::sync::Notify::new(),
            clock,
            plugins,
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
                    Self(service).ask();
                }
            });
        }
    }

    fn now(&self) -> DateTime<Utc> {
        (self.0.clock)()
    }

    /// The member's settings for the workspace about to open, or as they
    /// just changed them. Turning the prompt off counts at once: the watch
    /// list is empty before anything is read, even while a slow read that
    /// began with it on is still running.
    pub fn set_settings(&self, settings: ArrivalSettings) {
        let mut state = locked(&self.0.state);
        state.settings = settings;
        if state.engine.is_some() && !state.settings.asks() {
            state.places.clear();
            self.publish(Watch::default());
        }
    }

    /// Whose workspace is open, by workspace, member and session: `None`
    /// while none is. Something asked in one session never counts in the
    /// next, even of the same member.
    pub fn whose(&self) -> Option<(uuid::Uuid, uuid::Uuid, u64)> {
        let state = locked(&self.0.state);
        let caller = state.engine.as_ref()?.caller();
        Some((caller.tenant_id(), caller.user_id(), state.session))
    }

    pub fn settings(&self) -> ArrivalSettings {
        locked(&self.0.state).settings.clone()
    }

    /// A workspace opened: `engine` reads it as its member.
    pub fn opened(&self, engine: ObjectService) {
        locked(&self.0.state).engine = Some(engine);
        self.ask();
        // An answer given before the workspace opened is read now.
        self.0.prompted.notify_waiters();
    }

    /// The workspace closed: the member signed out or closed it, or the
    /// device was wiped. Nothing is watched from now on, and prompts not
    /// yet answered are dropped.
    pub fn closed(&self) {
        let mut state = locked(&self.0.state);
        *state = State {
            session: state.session + 1,
            ..State::default()
        };
        self.publish(Watch::default());
    }

    /// The workspace is no longer open, and nobody closed it: it failed to
    /// open, the app is starting, or the app is quitting with the member
    /// still signed in. Nothing is read; what the phone watches stays as
    /// it is.
    pub fn detached(&self) {
        let mut state = locked(&self.0.state);
        state.engine = None;
        state.places.clear();
        state.offered = false;
    }

    /// Waits for the engine reads that began before [`Self::closed`]. The
    /// controller calls it before a workspace's files are closed or deleted.
    pub async fn drained(&self) {
        drop(self.0.gate.write().await);
    }

    /// The phone is unlocked and the app knows what it holds: with no
    /// workspace open, nothing is watched.
    pub fn settle(&self) {
        let state = locked(&self.0.state);
        if state.engine.is_none() {
            self.publish(Watch::default());
        }
    }

    /// Makes `watch` the list. Called with the state locked, so a list made
    /// from it is never published after a later close or turn-off.
    fn publish(&self, watch: Watch) {
        self.0.watch.send_if_modified(|current| {
            let changed = current.as_ref() != Some(&watch);
            if changed {
                *current = Some(watch);
            }
            changed
        });
    }

    /// The watch list as it is now: `None` while it is not yet known.
    pub fn watching(&self) -> Option<Watch> {
        self.0.watch.borrow().clone()
    }

    /// Follows the watch list.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<Option<Watch>> {
        let mut receiver = self.0.watch.subscribe();
        // The list as it is now is the subscriber's first change.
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

    /// Reads, as the member, what the phone should watch now, and makes it
    /// the watch list. With no workspace open the list is left as it is:
    /// [`Self::closed`] and [`Self::settle`] empty it. A locked lease
    /// empties it; any other failure (the phone locked the workspace's
    /// file) leaves it, since every circle ends with its own window.
    pub async fn refresh(&self) {
        let _reading = self.0.gate.read().await;
        // Held until this refresh has published: see `Inner::order`.
        let _ordered = self.0.order.lock().await;
        let (engine, settings) = {
            let state = locked(&self.0.state);
            (state.engine.clone(), state.settings.clone())
        };
        let Some(engine) = engine else {
            return;
        };
        if !settings.asks() {
            // Off: nothing is watched, whatever can or cannot be read.
            // The read below only says whether there is something to ask.
            let mut state = locked(&self.0.state);
            if state.engine.is_some() {
                state.places.clear();
                self.publish(Watch::default());
            }
        }
        let read = self.read(&engine, &settings).await;
        let mut state = locked(&self.0.state);
        // The workspace closed while this read: its answer is nobody's.
        if state.engine.is_none() {
            return;
        }
        // The member changed the setting while this read: the refresh that
        // follows every change answers with the new one.
        if state.settings != settings {
            return;
        }
        match read {
            Ok((offered, places)) => {
                state.offered = offered;
                state.places = places;
            }
            Err(ObjectError::Conflict(LEASE_EXPIRED)) => state.places.clear(),
            Err(error) => {
                tracing::debug!(%error, "arrival circles were not refreshed");
                return;
            }
        }
        let watch = self.watch_of(&state.places, &state.settings);
        self.publish(watch);
    }

    async fn read(
        &self,
        engine: &ObjectService,
        settings: &ArrivalSettings,
    ) -> Result<(bool, Vec<Place>), ObjectError> {
        let plugins: Vec<&plugin_contract::Manifest> = self.0.plugins.iter().collect();
        // A standalone workspace has no lease and never locks.
        let lease = match engine.lease().await {
            Ok(lease) if lease.locked => return Err(ObjectError::Conflict(LEASE_EXPIRED)),
            Ok(lease) => lease.expires_at,
            Err(ObjectError::PermissionDenied) => None,
            Err(error) => return Err(error),
        };
        let mut answer = engine.arrival_candidates(&plugins).await?;
        let offered = !answer.prompts.is_empty();
        let positions = self.0.positions.get().filter(|_| settings.asks());
        if let Some(positions) = positions.filter(|_| !answer.unplaced.is_empty()) {
            // Nothing is asked about once its window is over.
            let now = self.now();
            let mut due: Vec<_> = answer.unplaced;
            due.retain(|record| window_of(record.starts, record.ends).1 > now);
            let wanted: Vec<Wanted> = due
                .iter()
                .map(|record| Wanted {
                    object: record.object.clone(),
                    record: record.record.clone(),
                    path: record.address.clone(),
                })
                .collect();
            let known = positions.places(engine, &wanted).await;
            for (record, known) in due.into_iter().zip(known) {
                if let Some(Known::At {
                    latitude,
                    longitude,
                    precise: true,
                }) = known
                {
                    answer.candidates.push(record.at(latitude, longitude));
                }
            }
        }
        let places = match (&settings.key, settings.on) {
            (Some(key), true) => plan(
                &answer.candidates,
                self.now(),
                settings.radius_m,
                lease,
                key,
            ),
            _ => Vec::new(),
        };
        Ok((offered, places))
    }

    fn watch_of(&self, places: &[Place], settings: &ArrivalSettings) -> Watch {
        let plugins: Vec<&plugin_contract::Manifest> = self.0.plugins.iter().collect();
        let mut watch = Watch::default();
        for place in places {
            let Some(texts) = arrival_texts(&plugins, &place.prompt, settings.language()) else {
                continue;
            };
            let text = PromptText {
                question: texts.question,
                accept: texts.accept,
                decline: texts.decline,
            };
            let prompt = match watch.prompts.iter().position(|known| *known == text) {
                Some(index) => index,
                None => {
                    watch.prompts.push(text);
                    watch.prompts.len() - 1
                }
            };
            watch.circles.push(Circle {
                prompt,
                ..place.circle.clone()
            });
        }
        watch
    }

    /// What the settings screen shows.
    pub fn status(&self) -> ArrivalStatus {
        let state = locked(&self.0.state);
        ArrivalStatus {
            offered: state.engine.is_some() && state.offered,
            enabled: state.settings.on,
            radius_m: state.settings.radius_m,
            watched: state.places.len(),
        }
    }

    /// The native plugin reports the phone entered the circle `token`
    /// while the app was in front of the member (`accepted` false), or
    /// that the member answered the lock screen's question for it with the
    /// prompt's action (`accepted` true). Nothing is read or written here:
    /// the token waits for the web shell, which asks or runs the action.
    pub fn report(&self, token: &str, accepted: bool) {
        // Only what a token can be is kept.
        if token.len() != 32 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
            return;
        }
        {
            // Kept even before a workspace is open: an answer given on the
            // lock screen can arrive before the member's workspace does.
            // Whether the prompt is on is decided when it is read.
            let mut state = locked(&self.0.state);
            // Asked about already: not again until the member has left
            // and come back after the first record's start. A yes given
            // on the lock screen is an answer, not a question.
            if !accepted && !Self::may_ask(&state, token, self.now()) {
                return;
            }
            state.pending.retain(|pending| pending.token != token);
            if state.pending.len() == PROMPTS_MAX {
                state.pending.pop_front();
            }
            state.pending.push_back(Pending {
                token: token.to_owned(),
                accepted,
                at: self.now(),
            });
        }
        self.0.prompted.notify_waiters();
    }

    fn may_ask(state: &State, token: &str, now: DateTime<Utc>) -> bool {
        let Some(asked) = state.asked.get(token) else {
            return true;
        };
        let starts = state
            .places
            .iter()
            .find(|place| place.circle.token == token)
            .map(|place| place.circle.starts);
        asks_again(asked.left, starts, now.timestamp())
    }

    /// The phone left the circle `token`. Only a place already asked about
    /// remembers it.
    pub fn left(&self, token: &str) {
        if let Some(asked) = locked(&self.0.state).asked.get_mut(token) {
            asked.left = true;
        }
    }

    /// The next question for the member, waiting up to `wait` for one. The
    /// token is resolved now, as the member: the records it stands for
    /// that are still due and that the action would still run on. A prompt
    /// the member did not answer, for a place where nothing is due any
    /// more, is dropped without a word.
    pub async fn next_prompt(&self, wait: Duration) -> Option<Prompt> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.0.prompted.notified();
            // Without a workspace an answer waits for one to open.
            let taken = {
                let mut state = locked(&self.0.state);
                match state.engine {
                    Some(_) => state.pending.pop_front(),
                    None => None,
                }
            };
            match taken {
                Some(pending) => {
                    if let Some(prompt) = self.resolve(&pending).await {
                        return Some(prompt);
                    }
                }
                None => {
                    if tokio::time::timeout_at(deadline, notified).await.is_err() {
                        return None;
                    }
                }
            }
        }
    }

    async fn resolve(&self, pending: &Pending) -> Option<Prompt> {
        let now = self.now();
        let waited = (now - pending.at).to_std().unwrap_or_default();
        if waited > ANSWER_WAIT {
            return None;
        }
        // What the token stands for now, not when the circle was made.
        self.refresh().await;
        let mut state = locked(&self.0.state);
        state.engine.as_ref()?;
        if !state.settings.on {
            return None;
        }
        let plugins: Vec<&plugin_contract::Manifest> = self.0.plugins.iter().collect();
        let place = state
            .places
            .iter()
            .find(|place| place.circle.token == pending.token);
        let records = place.map(|place| due(place, now)).unwrap_or_default();
        if records.is_empty() && !pending.accepted {
            return None;
        }
        let prompt_id = place
            .map(|place| place.prompt.clone())
            .or_else(|| state.places.first().map(|place| place.prompt.clone()));
        let texts =
            prompt_id.and_then(|id| arrival_texts(&plugins, &id, state.settings.language()));
        // The member is asked now, or has answered: remembered here until
        // the app ends, and by the native plugin beyond it, so the place
        // is not asked about again while they stay.
        let remembered = now - Span::hours(ASKED_FOR_HOURS);
        state.asked.retain(|_, asked| asked.at >= remembered);
        state.asked.insert(
            pending.token.clone(),
            Asked {
                at: now,
                left: false,
            },
        );
        drop(state);
        Some(Prompt {
            accepted: pending.accepted,
            question_here: texts
                .as_ref()
                .map(|texts| texts.question_here.clone())
                .unwrap_or_default(),
            accept: texts
                .as_ref()
                .map(|texts| texts.accept.clone())
                .unwrap_or_default(),
            decline: texts
                .as_ref()
                .map(|texts| texts.decline.clone())
                .unwrap_or_default(),
            records: records
                .into_iter()
                .map(|record| PromptRecord {
                    object: record.object,
                    id: record.record,
                    name: record.name,
                    action: record.action,
                    version: record.version,
                })
                .collect(),
        })
    }
}

/// What a native plugin holding `device.arrival` reaches: the circles to
/// watch, and a way to say a circle was entered or its prompt answered. It
/// reads no record and learns no name.
#[derive(Debug, Clone)]
pub struct ArrivalHandle {
    service: ArrivalService,
    watch: tokio::sync::watch::Receiver<Option<Watch>>,
}

/// The app is closing: the watch list has no more changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrivalEnded;

impl ArrivalHandle {
    pub(crate) fn new(service: ArrivalService) -> Self {
        let watch = service.subscribe();
        Self { service, watch }
    }

    /// The watch list once it is known, and then each time it changes:
    /// exactly the circles the OS should hold.
    pub async fn changed(&mut self) -> Result<Watch, ArrivalEnded> {
        loop {
            self.watch.changed().await.map_err(|_| ArrivalEnded)?;
            if let Some(watch) = self.watch.borrow_and_update().clone() {
                return Ok(watch);
            }
        }
    }

    /// The phone entered the circle `token` with the app in front.
    pub fn entered(&self, token: &str) {
        self.service.report(token, false);
    }

    /// The member answered the lock screen's question for `token` with the
    /// prompt's action, on an unlocked phone.
    pub fn accepted(&self, token: &str) {
        self.service.report(token, true);
    }

    /// The phone left the circle `token`.
    pub fn left(&self, token: &str) {
        self.service.left(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    const PROMPT: &str = "example.work:start_task";
    /// About 111 metres of latitude.
    const STEP: f64 = 0.001;

    fn at(hour: u32, minute: u32) -> DateTime<Utc> {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 23)
            .and_then(|day| day.and_hms_opt(hour, minute, 0))
            .expect("a time")
            .and_utc()
    }

    fn task(
        record: &str,
        starts: DateTime<Utc>,
        hours: Option<i64>,
        place: f64,
    ) -> ArrivalCandidate {
        ArrivalCandidate {
            prompt: PROMPT.into(),
            object: "example.work:task".into(),
            record: record.into(),
            name: format!("Task {record}"),
            version: 1,
            action: "start".into(),
            starts,
            ends: hours.map(|hours| starts + Span::hours(hours)),
            latitude: 38.7 + place,
            longitude: -9.14,
        }
    }

    fn records(place: &Place) -> Vec<&str> {
        place
            .records
            .iter()
            .map(|record| record.record.as_str())
            .collect()
    }

    #[test]
    fn the_radius_stays_between_fifty_and_five_hundred_metres() {
        assert_eq!(clamp_radius(150), 150);
        assert_eq!(clamp_radius(50), 50);
        assert_eq!(clamp_radius(500), 500);
        assert_eq!(clamp_radius(49), 50);
        assert_eq!(clamp_radius(0), 50);
        assert_eq!(clamp_radius(-20), 50);
        assert_eq!(clamp_radius(501), 500);
        assert_eq!(clamp_radius(i64::MAX), 500);
        assert_eq!(ArrivalSettings::default().radius_m, 150);
        assert!(!ArrivalSettings::default().on, "off until turned on");
    }

    #[test]
    fn a_record_is_asked_about_from_an_hour_before_its_start_to_its_end() {
        let timed = task("a", at(10, 0), Some(1), 0.0);
        assert_eq!(window(&timed), (at(9, 0), at(11, 0)));
        // With no end, or one that is not after the start: two hours.
        let open = task("b", at(10, 0), None, 0.0);
        assert_eq!(window(&open), (at(9, 0), at(12, 0)));
        let backwards = task("c", at(10, 0), Some(-1), 0.0);
        assert_eq!(window(&backwards), (at(9, 0), at(12, 0)));
    }

    #[test]
    fn distances_are_in_metres() {
        let here = (38.7, -9.14);
        assert!(metres_between(here, here) < 0.001);
        let north = metres_between(here, (38.7 + STEP, -9.14));
        assert!((110.0..112.5).contains(&north), "{north}");
        let far = metres_between((38.7223, -9.1393), (41.1579, -8.6291));
        assert!((270_000.0..280_000.0).contains(&far), "{far}");
    }

    #[test]
    fn todays_records_are_watched_in_order_of_start() {
        let candidates = [
            task("late", at(15, 0), Some(1), 2.0 * STEP),
            task("early", at(9, 0), Some(1), 0.0),
            task("noon", at(12, 0), Some(1), STEP),
        ];
        let places = plan(&candidates, at(8, 0), 150, None, KEY);
        assert_eq!(
            places.iter().map(records).collect::<Vec<_>>(),
            [["early"], ["noon"], ["late"]]
        );
        let first = &places[0].circle;
        assert_eq!((first.latitude, first.longitude), (38.7, -9.14));
        assert_eq!(first.radius_m, 150);
        assert_eq!(
            (first.not_before, first.not_after),
            (at(8, 0).timestamp(), at(10, 0).timestamp())
        );
        assert_eq!(places[0].prompt, PROMPT);
        // A record whose window is over is no longer watched.
        let later = plan(&candidates, at(12, 30), 150, None, KEY);
        assert_eq!(
            later.iter().map(records).collect::<Vec<_>>(),
            [["noon"], ["late"]]
        );
        assert!(plan(&candidates, at(16, 0), 150, None, KEY).is_empty());
        // The member's radius is the circle's, within its limits.
        assert_eq!(
            plan(&candidates, at(8, 0), 9, None, KEY)[0].circle.radius_m,
            50
        );
        assert_eq!(
            plan(&candidates, at(8, 0), 9000, None, KEY)[0]
                .circle
                .radius_m,
            500
        );
    }

    #[test]
    fn at_most_twenty_circles_are_watched_the_earliest_first() {
        let candidates: Vec<_> = (0..30_u32)
            .rev()
            .map(|index| {
                task(
                    &format!("r{index:02}"),
                    at(8, 0) + Span::minutes(i64::from(index) * 10),
                    Some(1),
                    f64::from(index) * STEP,
                )
            })
            .collect();
        let places = plan(&candidates, at(7, 0), 150, None, KEY);
        assert_eq!(places.len(), MAX_CIRCLES);
        assert_eq!(records(&places[0]), ["r00"]);
        assert_eq!(records(&places[19]), ["r19"]);
        // As the day goes on, the next ones take the places of those over.
        let later = plan(&candidates, at(10, 0), 150, None, KEY);
        assert_eq!(later.len(), MAX_CIRCLES);
        assert_eq!(records(&later[0]), ["r07"]);
        assert_eq!(records(&later[19]), ["r26"]);
    }

    #[test]
    fn two_records_due_at_one_place_share_a_circle() {
        let candidates = [
            task("first", at(10, 0), Some(1), 0.0),
            // Twenty metres away and overlapping: the same place.
            task("second", at(10, 30), Some(2), 0.000_18),
            // The same spot, long after: a circle of its own.
            task("evening", at(18, 0), Some(1), 0.0),
            // Overlapping, a hundred metres away: another place.
            task("nearby", at(10, 15), Some(1), STEP),
        ];
        let places = plan(&candidates, at(8, 0), 150, None, KEY);
        assert_eq!(
            places.iter().map(records).collect::<Vec<_>>(),
            [vec!["first", "second"], vec!["nearby"], vec!["evening"]]
        );
        let shared = &places[0];
        // One circle, at the first record's spot, open while either is.
        assert_eq!(shared.circle.latitude, 38.7);
        assert_eq!(
            (shared.circle.not_before, shared.circle.not_after),
            (at(9, 0).timestamp(), at(12, 30).timestamp())
        );
        // Which of them is due depends on when the member is asked.
        let names = |now| {
            due(shared, now)
                .into_iter()
                .map(|record| record.record)
                .collect::<Vec<_>>()
        };
        assert_eq!(names(at(9, 10)), ["first"]);
        assert_eq!(names(at(10, 0)), ["first", "second"]);
        assert_eq!(names(at(12, 0)), ["second"]);
        assert!(names(at(13, 0)).is_empty());
        // Tokens differ by place, and a shared circle has one.
        let tokens: std::collections::BTreeSet<_> =
            places.iter().map(|place| &place.circle.token).collect();
        assert_eq!(tokens.len(), 3);
    }

    #[test]
    fn a_place_is_asked_about_again_only_after_leaving_and_after_its_start() {
        let starts = at(9, 0).timestamp();
        // Still there, before or after the start: no.
        assert!(!asks_again(false, Some(starts), at(8, 30).timestamp()));
        assert!(!asks_again(false, Some(starts), at(9, 30).timestamp()));
        // Left and came back before the start: too early again.
        assert!(!asks_again(true, Some(starts), at(8, 45).timestamp()));
        // Left and came back at or after the start: asked.
        assert!(asks_again(true, Some(starts), starts));
        assert!(asks_again(true, Some(starts), at(9, 30).timestamp()));
        // The start a shared circle carries is its earliest record's.
        let candidates = [
            task("b", at(11, 0), Some(1), 0.0),
            task("a", at(9, 0), Some(3), 0.0),
        ];
        let places = plan(&candidates, at(8, 30), 150, None, KEY);
        assert_eq!(places.len(), 1);
        assert_eq!(places[0].circle.starts, starts);
    }

    fn circle(token: &str, opens: DateTime<Utc>, starts: DateTime<Utc>, hours: i64) -> Circle {
        Circle {
            token: token.into(),
            latitude: 38.7,
            longitude: -9.14,
            radius_m: 150,
            not_before: opens.timestamp(),
            not_after: (starts + Span::hours(hours)).timestamp(),
            starts: starts.timestamp(),
            prompt: 0,
        }
    }

    #[test]
    fn what_a_native_half_remembers_of_a_place_it_asked_about() {
        let here = circle("aa", at(8, 0), at(9, 0), 1);
        let mut places = AskedPlaces::default();
        // Outside the circle's window nothing is asked or remembered.
        assert!(!places.enters(&here, at(7, 59).timestamp()));
        assert!(!places.enters(&here, at(10, 1).timestamp()));
        assert!(places.is_empty() && !places.inside("aa"));
        // Asked the first time, and not again while the phone stays.
        assert!(places.enters(&here, at(8, 30).timestamp()));
        assert!(places.inside("aa"));
        assert!(!places.enters(&here, at(8, 31).timestamp()));
        assert!(!places.enters(&here, at(9, 30).timestamp()));
        // Kept: the token, that the phone has not left, the window's end.
        let kept = String::from_utf8(places.to_stored()).expect("text");
        assert_eq!(
            kept,
            format!(r#"{{"aa":{{"left":false,"until":{}}}}}"#, here.not_after)
        );
        // Left: remembered once, and only for a place asked about.
        assert!(places.leaves("aa"));
        assert!(!places.leaves("aa") && !places.leaves("bb"));
        assert!(!places.inside("aa"));
        // Back before the start: too early. After it: asked again.
        assert!(!places.enters(&here, at(8, 50).timestamp()));
        assert!(places.enters(&here, at(9, 5).timestamp()));
        // Two questions are five minutes apart, whatever else holds.
        assert!(places.leaves("aa"));
        assert!(!places.enters(&here, at(9, 9).timestamp()));
        assert!(places.enters(&here, at(9, 10).timestamp()));

        // After a restart the same holds, but for the five minutes: when
        // the member was asked is never kept.
        assert!(places.leaves("aa"));
        let mut again = AskedPlaces::stored(&places.to_stored());
        assert!(!again.inside("aa"));
        assert!(again.enters(&here, at(9, 11).timestamp()));
        let mut again = AskedPlaces::stored(&again.to_stored());
        assert!(again.inside("aa"));
        assert!(!again.enters(&here, at(9, 30).timestamp()));
        // Bytes that are not a memory read as nothing remembered.
        for bad in [&b""[..], b"null", b"[]", b"{\"aa\":{\"left\":false}}"] {
            assert!(AskedPlaces::stored(bad).is_empty());
        }
        assert!(
            AskedPlaces::stored(br#"{"aa":{"left":false,"until":1,"at":2}}"#).is_empty(),
            "nothing else is read"
        );
    }

    /// One step of a case in `tests/asked_places.json`.
    #[derive(Deserialize)]
    #[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
    enum Step {
        /// The phone entered a circle at a time: whether the member is asked.
        Enter {
            circle: Window,
            at: i64,
            asks: bool,
        },
        /// `count` circles entered at a time, `t00` on, each ending a
        /// second after the one before.
        Fill {
            count: usize,
            at: i64,
        },
        /// The phone left, or the OS answered "outside".
        Leave {
            token: String,
            changed: bool,
        },
        Outside {
            token: String,
            changed: bool,
        },
        /// The question could not be shown.
        NotShown {
            token: String,
        },
        /// The app said what is watched.
        Watch {
            circles: Vec<Window>,
        },
        /// The app ended and started again at a time.
        Restart {
            at: i64,
        },
        /// What is kept, exactly.
        Kept {
            is: serde_json::Value,
        },
        /// The places the OS is asked about.
        Unsure {
            is: Vec<String>,
        },
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Window {
        token: String,
        not_before: i64,
        not_after: i64,
        starts: i64,
    }

    impl Window {
        fn circle(&self) -> Circle {
            Circle {
                token: self.token.clone(),
                latitude: 38.7,
                longitude: -9.14,
                radius_m: 150,
                not_before: self.not_before,
                not_after: self.not_after,
                starts: self.starts,
                prompt: 0,
            }
        }
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        name: String,
        steps: Vec<Step>,
    }

    #[test]
    fn the_table_of_cases_a_native_half_follows() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/asked_places.json")).expect("the table");
        assert!(cases.len() >= 7, "the table lost cases");
        for case in cases {
            let name = &case.name;
            let mut places = AskedPlaces::default();
            for (index, step) in case.steps.iter().enumerate() {
                let step_name = format!("{name}, step {}", index + 1);
                match step {
                    Step::Enter { circle, at, asks } => {
                        assert_eq!(places.enters(&circle.circle(), *at), *asks, "{step_name}");
                    }
                    Step::Fill { count, at } => {
                        for index in 0..*count {
                            let window = Window {
                                token: format!("t{index:02}"),
                                not_before: 0,
                                not_after: at + 1 + i64::try_from(index).expect("small"),
                                starts: 0,
                            };
                            assert!(places.enters(&window.circle(), *at), "{step_name}");
                        }
                    }
                    Step::Leave { token, changed } | Step::Outside { token, changed } => {
                        assert_eq!(places.leaves(token), *changed, "{step_name}");
                    }
                    Step::NotShown { token } => places.not_asked(token),
                    Step::Watch { circles } => {
                        let circles: Vec<Circle> = circles.iter().map(Window::circle).collect();
                        places.watched(&circles);
                    }
                    Step::Restart { at } => {
                        places = AskedPlaces::stored(&places.to_stored());
                        places.expire(*at);
                    }
                    Step::Kept { is } => {
                        let kept: serde_json::Value =
                            serde_json::from_slice(&places.to_stored()).expect("json");
                        assert_eq!(&kept, is, "{step_name}");
                    }
                    Step::Unsure { is } => assert_eq!(&places.unsure(), is, "{step_name}"),
                }
            }
        }
    }

    #[test]
    fn what_was_asked_is_forgotten_with_its_circle_and_never_grows() {
        let mut places = AskedPlaces::default();
        let one = circle("aa", at(8, 0), at(9, 0), 1);
        let two = circle("bb", at(8, 0), at(9, 0), 3);
        assert!(places.enters(&one, at(8, 30).timestamp()));
        assert!(places.enters(&two, at(8, 30).timestamp()));
        // A launch forgets only what is over.
        places.expire(at(9, 59).timestamp());
        assert!(places.inside("aa") && places.inside("bb"));
        places.expire(at(10, 1).timestamp());
        assert!(!places.inside("aa") && places.inside("bb"));
        // The list the app hands over: what it does not watch is
        // forgotten, and a window that moved is the place's from then on.
        let moved = circle("bb", at(8, 0), at(9, 0), 1);
        places.watched(std::slice::from_ref(&moved));
        places.expire(at(10, 1).timestamp());
        assert!(places.is_empty(), "the window ended with its circle");
        assert!(places.enters(&two, at(9, 0).timestamp()));
        places.watched(std::slice::from_ref(&one));
        assert!(places.is_empty(), "no longer watched");
        assert!(places.enters(&two, at(9, 0).timestamp()));
        places.watched(&[]);
        assert!(places.is_empty(), "an empty list forgets everything");
        assert_eq!(places.to_stored(), b"{}");

        // Never more than the limit: the place that ends first goes.
        let mut places = AskedPlaces::default();
        for index in 0..=ASKED_PLACES_MAX {
            let hours = i64::try_from(index).expect("small") + 1;
            let place = circle(&format!("t{index:02}"), at(8, 0), at(9, 0), hours);
            assert!(places.enters(&place, at(8, 30).timestamp()));
        }
        assert_eq!(places.0.len(), ASKED_PLACES_MAX);
        assert!(!places.inside("t00") && places.inside("t01"));
    }

    #[test]
    fn a_token_names_nothing_and_is_the_same_every_time() {
        let record = task("vis0000000000042", at(10, 0), Some(1), 0.0);
        let one = token(KEY, PROMPT, &record);
        assert_eq!(one.len(), 32);
        assert!(one.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!one.contains("42") || !one.contains("vis"), "{one}");
        assert_eq!(token(KEY, PROMPT, &record), one, "stable across launches");
        // Another device's key, another record or another prompt: another.
        let other_key = KEY.replace('0', "1");
        assert_ne!(token(&other_key, PROMPT, &record), one);
        assert_ne!(
            token(
                KEY,
                PROMPT,
                &task("vis0000000000043", at(10, 0), Some(1), 0.0)
            ),
            one
        );
        assert_ne!(token(KEY, "example.work:other", &record), one);
        // Rescheduling or moving the record keeps its token: the OS's
        // circle is replaced, the prompt already shown still resolves.
        assert_eq!(
            token(
                KEY,
                PROMPT,
                &task("vis0000000000042", at(14, 0), None, STEP)
            ),
            one
        );
    }

    #[test]
    fn a_circle_never_outlives_the_offline_lease() {
        let candidates = [
            task("soon", at(10, 0), Some(1), 0.0),
            task("after", at(14, 0), Some(1), STEP),
        ];
        let places = plan(&candidates, at(8, 0), 150, Some(at(10, 30)), KEY);
        // The first is cut short at the lease; the second starts after it
        // has run out, so it is not watched at all.
        assert_eq!(places.iter().map(records).collect::<Vec<_>>(), [["soon"]]);
        assert_eq!(places[0].circle.not_after, at(10, 30).timestamp());
        assert!(plan(&candidates, at(8, 0), 150, Some(at(7, 0)), KEY).is_empty());
    }

    #[test]
    fn turning_it_on_makes_a_key_and_turning_it_off_drops_it() {
        let on = ArrivalSettings::default().turned(true);
        assert!(on.on);
        let key = on.key.clone().expect("a key");
        assert_eq!(key.len(), 64);
        // Turning it on again keeps the key, so tokens stay.
        assert_eq!(on.clone().turned(true).key, Some(key.clone()));
        let off = on.turned(false);
        assert!(!off.on && off.key.is_none());
        assert_ne!(off.turned(true).key, Some(key), "a new key each time");
        // The key is never printed.
        let printed = format!("{:?}", ArrivalSettings::default().turned(true));
        assert!(!printed.contains("key"), "{printed}");
    }

    #[test]
    fn a_language_is_a_short_tag() {
        assert_eq!(language_tag("pt-PT").as_deref(), Some("pt-PT"));
        assert_eq!(language_tag("en").as_deref(), Some("en"));
        for bad in ["", "e", "pt_PT", "pt-", "en\n", &"x".repeat(36)] {
            assert_eq!(language_tag(bad), None, "{bad:?}");
        }
    }
}
