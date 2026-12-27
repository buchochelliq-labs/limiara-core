//! Address lookup for guided create (ADR 0046 §4): suggestions while the
//! member types, and the parts of the address they pick, from the
//! platform's address engine ([`crate::address_engines`]). Nothing here
//! knows which engine that is.
//!
//! - `GET /api/device/address-lookup` answers whether lookup can be used
//!   here, whether the workspace has it on, who
//!   provides it, the pause to wait after typing, and how many lookups are
//!   left today.
//! - `GET /api/device/address-lookup/suggestions?text=` answers
//!   suggestions for what the member typed.
//! - `GET /api/device/address-lookup/place?text=` answers the address the
//!   text names, part by part, or `null`.
//! - `GET /api/device/address-lookup/list` answers the places that are
//!   picked from a list in the app ([`crate::place_lists`]), which sends
//!   nothing and has none of the guards below.
//!
//! The shell guards every lookup, whatever the web asks (§4.3, §4.4):
//!
//! - **On by default, off when the workspace turns it off**
//!   ([`LookupSwitch`]): on unless the open workspace's setting for this
//!   platform is off ([`WorkspaceSwitch`]); off when no workspace is open.
//! - **Only what the member typed is sent**: text of at least three
//!   characters, at most 200, with no control characters. Suggestions also
//!   take the workspace's country, with a broad region for it
//!   ([`crate::country_region`]), so that a street and its number are found
//!   there first. The country is the one of the time zone the workspace
//!   chose or, while it has chosen none, the one the device is set to
//!   ([`crate::device_region`]); never the phone's zone or position. The
//!   page can neither give nor read it: it is told whether one is used.
//!   Finding an address never takes it, whatever the engine.
//! - **Paced and capped**: at most a few lookups a second, and a daily
//!   cap for the device's member, counted across restarts. The cap, the
//!   rate and the pause are configuration ([`Limits`]), read from the
//!   app's `tauri.conf.json`, never constants in code. One that was never
//!   sent, such as without a connection, is not counted.
//! - **Results are untrusted**: each part is trimmed, stripped of control
//!   characters and cut to the address field's limits, the country is
//!   checked against ISO 3166-1, and coordinates out of range are dropped.
//!   The coordinates are for showing the pin only: an engine's terms may
//!   not let them be stored (§4.4), which the caller must respect.
//! - Nothing is kept: no suggestion, query or result is written anywhere.
//!   Only today's count is.
//!
//! The device's own lookups of the addresses on a map ([`Positions`], ADR
//! 0046 §4.4) go through the same switch, rate, pause and cap. That the
//! workspace also said yes to those, what they keep and for how long are
//! `platform_device::positions`'s.

use chrono::{Local, NaiveDate};
use http::{Method, Request, Response, StatusCode};
use platform_device::positions::{Found, NotLookedUp, PositionSource};
use platform_objects::address::{is_country, LINE_MAX, LOCALITY_MAX, POSTCODE_MAX};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The shell route for lookup's state.
pub const LOOKUP_PATH: &str = "/api/device/address-lookup";
/// The shell route for suggestions.
pub const SUGGESTIONS_PATH: &str = "/api/device/address-lookup/suggestions";
/// The shell route for one address.
pub const PLACE_PATH: &str = "/api/device/address-lookup/place";

/// The fewest characters sent: lookups start after three (§4.3).
pub const MIN_CHARS: usize = 3;
/// The most characters sent.
pub const MAX_CHARS: usize = 200;
/// The most suggestions answered for one text, whatever the engine gives.
/// An engine may give fewer: Apple Maps gives up to 15.
pub const MOST_SUGGESTIONS: usize = 100;
/// The most characters of a suggestion's own id. A longer one is left out:
/// cut, it would name something else.
pub const MOST_ID_CHARS: usize = 512;
/// How long an engine may take to answer: longer than the phone's maps
/// wait for themselves.
const ANSWER_WITHIN: Duration = Duration::from_secs(15);

/// One address as the platform found it, before it is checked.
pub use device_places::Place;
/// A broad region to suggest addresses in first.
pub use device_places::Region;
/// One suggestion, as the platform words it.
pub use device_places::Suggestion;
/// Why a lookup failed.
pub use device_places::{PlacesError, Trouble};

pub use crate::address_engines::{AddressSource, Near};
use crate::device_region::{DeviceRegion, NoRegion};
use crate::place_lists::{Lists, LIST_PATH};

/// What the workspace decided about address lookup on this platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Turned on: lookups may be made, for a workspace in `country` (ISO
    /// 3166-1 alpha-2) or, when it chose none, on a device set to it.
    On { country: Option<&'static str> },
    /// Turned off, or there is no workspace to decide.
    Off,
}

/// Whether a decision is asked for with the country, which may have to be
/// read from the device: only suggestions and the state use one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Country {
    Wanted,
    NotRead,
}

/// Whether the workspace has turned address lookup on.
#[async_trait::async_trait]
pub trait LookupSwitch: Send + Sync {
    /// The decision, with the country only where it is [`Country::Wanted`].
    async fn decision(&self, wanted: Country) -> Decision;

    /// The country whose places are listed on the device
    /// ([`crate::place_lists`]). Nothing is sent for a list, so it does not
    /// ask whether lookup is on. `None` when no workspace is open.
    async fn country(&self) -> Option<&'static str> {
        None
    }
}

/// Lookup stays off, whatever the workspace says: a device with no maps.
pub struct Off;

#[async_trait::async_trait]
impl LookupSwitch for Off {
    async fn decision(&self, _: Country) -> Decision {
        Decision::Off
    }
}

/// Where the open workspace's address lookup setting is read.
#[async_trait::async_trait]
pub trait OpenSettings: Send + Sync {
    /// The open workspace's settings; `None` when no workspace is open or
    /// they cannot be read.
    async fn settings(&self) -> Option<platform_objects::WorkspaceSettings>;
}

/// The controller reads the open workspace's settings as its member, as
/// the bridge's settings route would: any member may read them.
#[async_trait::async_trait]
impl OpenSettings for platform_device::app::Controller {
    async fn settings(&self) -> Option<platform_objects::WorkspaceSettings> {
        self.workspace_settings().await
    }
}

/// The open workspace's decision for one platform (`ios`, `android` or
/// `web`), read afresh for every request, so a change applies at once.
pub struct WorkspaceSwitch {
    settings: Arc<dyn OpenSettings>,
    platform: &'static str,
    region: Arc<dyn DeviceRegion>,
}

impl WorkspaceSwitch {
    pub fn new(settings: Arc<dyn OpenSettings>, platform: &'static str) -> Self {
        Self {
            settings,
            platform,
            region: Arc::new(NoRegion),
        }
    }

    /// The country the device is set to, for a workspace that has chosen no
    /// time zone.
    pub fn with_region(mut self, region: Arc<dyn DeviceRegion>) -> Self {
        self.region = region;
        self
    }

    /// The country of the time zone the workspace chose or, while it has
    /// chosen none, the one the device is set to. A chosen zone always
    /// comes first, one of no country too.
    async fn country_in(
        &self,
        settings: &platform_objects::WorkspaceSettings,
    ) -> Option<&'static str> {
        match settings.time_zone {
            Some(_) => settings.chosen_country(),
            None => crate::device_region::country(self.region.as_ref()).await,
        }
    }
}

#[async_trait::async_trait]
impl LookupSwitch for WorkspaceSwitch {
    async fn decision(&self, wanted: Country) -> Decision {
        match self.settings.settings().await {
            None => Decision::Off,
            // On by default; off only when the workspace turned it off.
            Some(settings) if settings.address_lookup.on(self.platform) => Decision::On {
                country: match wanted {
                    Country::NotRead => None,
                    Country::Wanted => self.country_in(&settings).await,
                },
            },
            Some(_) => Decision::Off,
        }
    }

    async fn country(&self) -> Option<&'static str> {
        self.country_in(&self.settings.settings().await?).await
    }
}

/// How lookups are paced and capped: configuration, not code (§4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Lookups the device's member may make in a day.
    pub daily_cap: u32,
    /// Lookups in any one second.
    pub per_second: u32,
    /// How long the web waits after the last key before asking.
    pub pause_ms: u32,
}

impl Limits {
    /// The platform's starting values.
    pub const DEFAULT: Self = Self {
        daily_cap: 1_000,
        per_second: 3,
        pause_ms: 300,
    };

    /// The most each value may be. A smaller pause is not allowed either:
    /// it is a floor (see [`Limits::from_config`]).
    pub const CEILING: Self = Self {
        daily_cap: 2_000,
        per_second: 5,
        pause_ms: 2_000,
    };

    /// The shortest pause.
    pub const LEAST_PAUSE_MS: u32 = 200;

    /// The limits in the plugin's configuration (`plugins.device-places`
    /// in `tauri.conf.json`): `dailyCap`, `perSecond` and `pauseMs`. A
    /// value that is missing, unreadable or outside its bounds falls back
    /// to the default.
    pub fn from_config(config: Option<&Value>) -> Self {
        let read = |key: &str, least: u32, most: u32, default: u32| match config
            .and_then(|config| config.get(key))
        {
            None => default,
            Some(value) => {
                match value.as_u64().and_then(|n| u32::try_from(n).ok()) {
                    Some(n) if (least..=most).contains(&n) => n,
                    _ => {
                        eprintln!("address lookup: {key} is not between {least} and {most}; using {default}");
                        default
                    }
                }
            }
        };
        Self {
            daily_cap: read(
                "dailyCap",
                1,
                Self::CEILING.daily_cap,
                Self::DEFAULT.daily_cap,
            ),
            per_second: read(
                "perSecond",
                1,
                Self::CEILING.per_second,
                Self::DEFAULT.per_second,
            ),
            pause_ms: read(
                "pauseMs",
                Self::LEAST_PAUSE_MS,
                Self::CEILING.pause_ms,
                Self::DEFAULT.pause_ms,
            ),
        }
    }
}

/// Today's count, kept across restarts so a restart does not reset the
/// cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Count {
    day: NaiveDate,
    lookups: u32,
}

#[derive(Debug)]
struct Ledger {
    count: Count,
    recent: VecDeque<Instant>,
}

/// Why a lookup was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    TooFast,
    DailyLimit,
}

/// The shell's address lookup: the source, the switch, the limits and
/// today's count.
pub struct Lookups {
    source: Option<Arc<dyn AddressSource>>,
    switch: Arc<dyn LookupSwitch>,
    limits: Limits,
    ledger: Mutex<Ledger>,
    /// Where today's count is kept; `None` keeps it in memory only.
    file: Option<PathBuf>,
    /// How long the source may take to answer.
    within: Duration,
    /// The lists of places in the app.
    lists: Arc<Lists>,
}

impl Lookups {
    /// Lookup through `source`, when the device has one, turned on by
    /// `switch`, with today's count kept in `file`.
    pub fn new(
        source: Option<Arc<dyn AddressSource>>,
        switch: Arc<dyn LookupSwitch>,
        limits: Limits,
        file: Option<PathBuf>,
    ) -> Self {
        let today = Local::now().date_naive();
        let count = file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice::<Count>(&bytes).ok())
            .filter(|count| count.day == today)
            .unwrap_or(Count {
                day: today,
                lookups: 0,
            });
        Self {
            source,
            switch,
            limits,
            ledger: Mutex::new(Ledger {
                count,
                recent: VecDeque::new(),
            }),
            file,
            within: ANSWER_WITHIN,
            lists: Arc::new(Lists::over(&[])),
        }
    }

    /// The places that are picked from a list on the device.
    pub fn with_lists(mut self, lists: Lists) -> Self {
        self.lists = Arc::new(lists);
        self
    }

    /// The country to list the places of; not read in an app with no lists.
    async fn listed_country(&self) -> Option<&'static str> {
        if self.lists.is_empty() {
            return None;
        }
        self.switch.country().await
    }

    /// Waits for the source's `answer`, and drops it when it takes too long.
    async fn answered<T>(
        &self,
        answer: impl std::future::Future<Output = Result<T, PlacesError>>,
    ) -> Result<T, PlacesError> {
        tokio::time::timeout(self.within, answer)
            .await
            .unwrap_or_else(|_| {
                Err(PlacesError {
                    trouble: Trouble::NoAnswer,
                    message: "no answer in time".into(),
                })
            })
    }

    /// A device with no maps: lookup is never available.
    pub fn none() -> Self {
        Self::new(None, Arc::new(Off), Limits::DEFAULT, None)
    }

    /// Lookups left today.
    fn remaining(&self, today: NaiveDate) -> u32 {
        self.ledger
            .lock()
            .map(|ledger| {
                let used = if ledger.count.day == today {
                    ledger.count.lookups
                } else {
                    0
                };
                self.limits.daily_cap.saturating_sub(used)
            })
            .unwrap_or(0)
    }

    /// Counts one lookup made now, or says why it may not be.
    fn admit(&self, today: NaiveDate, now: Instant) -> Result<(), Refusal> {
        let mut ledger = self.ledger.lock().map_err(|_| Refusal::TooFast)?;
        if ledger.count.day != today {
            ledger.count = Count {
                day: today,
                lookups: 0,
            };
        }
        if ledger.count.lookups >= self.limits.daily_cap {
            return Err(Refusal::DailyLimit);
        }
        let second = Duration::from_secs(1);
        while ledger
            .recent
            .front()
            .is_some_and(|then| now.saturating_duration_since(*then) >= second)
        {
            ledger.recent.pop_front();
        }
        if ledger.recent.len() >= self.limits.per_second as usize {
            return Err(Refusal::TooFast);
        }
        ledger.recent.push_back(now);
        ledger.count.lookups += 1;
        // Kept while the ledger is held, so counts are written in the
        // order they were made and the last one written is the latest.
        if let Some(file) = &self.file {
            if let Err(error) = keep(file, &ledger.count) {
                eprintln!("address lookup: today's count could not be kept: {error}");
            }
        }
        Ok(())
    }

    /// Takes back one counted on `day` that was never sent.
    fn uncount(&self, day: NaiveDate) {
        let Ok(mut ledger) = self.ledger.lock() else {
            return;
        };
        if ledger.count.day != day {
            return;
        }
        ledger.count.lookups = ledger.count.lookups.saturating_sub(1);
        if let Some(file) = &self.file {
            if let Err(error) = keep(file, &ledger.count) {
                eprintln!("address lookup: today's count could not be kept: {error}");
            }
        }
    }

    /// Answers one request to the lookup routes.
    pub async fn respond(self: &Arc<Self>, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        if !matches!(*request.method(), Method::GET) {
            return crate::plain(StatusCode::METHOD_NOT_ALLOWED);
        }
        let path = request.uri().path();
        let today = Local::now().date_naive();
        if path == LIST_PATH {
            return self
                .lists
                .respond(request, self.listed_country().await)
                .await;
        }
        let lists = match path {
            LOOKUP_PATH => self.lists.state(self.listed_country().await).await,
            _ => Value::Null,
        };
        let Some(source) = self.source.clone() else {
            return match path {
                LOOKUP_PATH => crate::json_response(
                    StatusCode::OK,
                    &json!({"available": false, "on": false, "lists": lists}),
                ),
                _ => unavailable(),
            };
        };
        if path == LOOKUP_PATH {
            let engine = source.engine();
            let decision = self.switch.decision(engine.wants()).await;
            return crate::json_response(
                StatusCode::OK,
                &json!({
                    "available": true,
                    "on": decision != Decision::Off,
                    "engine": engine.id,
                    "provider": engine.name,
                    "company": engine.company,
                    "listsNumbers": engine.lists_numbers,
                    "needsConnection": engine.needs_connection,
                    "countryUsed": match decision {
                        Decision::On { country } => engine.near(country).is_some(),
                        Decision::Off => false,
                    },
                    "pauseMs": self.limits.pause_ms,
                    "minChars": MIN_CHARS,
                    "remainingToday": self.remaining(today),
                    "lists": lists,
                }),
            );
        }
        if path != SUGGESTIONS_PATH && path != PLACE_PATH {
            return crate::plain(StatusCode::NOT_FOUND);
        }
        let wanted = if path == SUGGESTIONS_PATH {
            source.engine().wants()
        } else {
            Country::NotRead
        };
        let Decision::On { country } = self.switch.decision(wanted).await else {
            return crate::problem(
                StatusCode::FORBIDDEN,
                "address_lookup.off",
                "address lookup is turned off for this workspace; type the address",
            );
        };
        let Some(text) = typed(request) else {
            return crate::problem(
                StatusCode::BAD_REQUEST,
                "address_lookup.text_invalid",
                "type at least 3 characters of the address, without line breaks",
            );
        };
        match self.admit(today, Instant::now()) {
            Ok(()) => {}
            Err(Refusal::TooFast) => {
                return crate::problem(
                    StatusCode::TOO_MANY_REQUESTS,
                    "address_lookup.too_fast",
                    "wait a moment, then try again",
                )
            }
            Err(Refusal::DailyLimit) => {
                return crate::problem(
                    StatusCode::TOO_MANY_REQUESTS,
                    "address_lookup.daily_limit",
                    "today's address lookups are used up; type the address",
                )
            }
        }
        let engine = source.engine();
        let provider = engine.name;
        let answered = if path == SUGGESTIONS_PATH {
            self.answered(source.suggest(&text, engine.near(country)))
                .await
                .map(|found| json!({"suggestions": suggestions(found), "provider": provider}))
        } else {
            let id = picked(request);
            self.answered(source.find(&text, id.as_deref()))
                .await
                .map(|found| json!({"place": found.and_then(checked), "provider": provider}))
        };
        match answered {
            Ok(body) => crate::json_response(StatusCode::OK, &body),
            Err(error) => {
                if error.trouble == Trouble::NotSent {
                    self.uncount(today);
                }
                eprintln!("address lookup failed: {error}");
                failed(provider)
            }
        }
    }
}

/// Looks up where addresses are for `platform_device::positions`, as one
/// more reader of the same lookups: it is counted, paced and switched off
/// with them.
pub struct Positions {
    lookups: Arc<Lookups>,
    source: Arc<dyn AddressSource>,
    platform: &'static str,
}

impl Positions {
    /// `None` on a device that has no maps to ask.
    pub fn over(lookups: &Arc<Lookups>, platform: &'static str) -> Option<Self> {
        Some(Self {
            source: lookups.source.clone()?,
            lookups: lookups.clone(),
            platform,
        })
    }
}

#[async_trait::async_trait]
impl PositionSource for Positions {
    fn platform(&self) -> &'static str {
        self.platform
    }

    fn pause(&self) -> Duration {
        Duration::from_millis(u64::from(self.lookups.limits.pause_ms))
    }

    async fn find(&self, text: &str) -> Result<Option<Found>, NotLookedUp> {
        if self.lookups.switch.decision(Country::NotRead).await == Decision::Off {
            return Err(NotLookedUp::Off);
        }
        let Some(text) = sendable(text) else {
            return Ok(None);
        };
        let today = Local::now().date_naive();
        self.lookups
            .admit(today, Instant::now())
            .map_err(|refusal| match refusal {
                Refusal::TooFast => NotLookedUp::TooFast,
                Refusal::DailyLimit => NotLookedUp::DailyLimit,
            })?;
        match self.lookups.answered(self.source.find(&text, None)).await {
            Ok(place) => Ok(place.and_then(position)),
            // What failed names no address, but nothing of it is logged.
            Err(error) => Err(match error.trouble {
                Trouble::NotSent => {
                    self.lookups.uncount(today);
                    NotLookedUp::Unreachable
                }
                Trouble::NoAnswer => NotLookedUp::Unreachable,
                Trouble::Other => NotLookedUp::Failed,
            }),
        }
    }
}

/// A place's parts as untrusted data; `None` without coordinates.
fn position(place: Place) -> Option<Found> {
    let text = |value, most| part(value, most).unwrap_or_default();
    Some(Found {
        number: text(place.number, LINE_MAX),
        street: text(place.street, LINE_MAX),
        postcode: text(place.postcode, POSTCODE_MAX),
        locality: text(place.locality, LOCALITY_MAX),
        region: text(place.region, LOCALITY_MAX),
        country: text(place.country, 2),
        latitude: place.latitude?,
        longitude: place.longitude?,
    })
}

/// Writes `count` to `file` whole: into a file beside it, then renamed
/// over it, so a restart reads either the old count or the new one and
/// never a half-written one.
fn keep(file: &std::path::Path, count: &Count) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(count).map_err(std::io::Error::other)?;
    let mut beside = file.as_os_str().to_owned();
    beside.push(".new");
    let beside = PathBuf::from(beside);
    std::fs::write(&beside, bytes)?;
    std::fs::rename(&beside, file)
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "address_lookup.unavailable",
        "this device cannot look up addresses; type the address",
    )
}

fn failed(provider: &str) -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::BAD_GATEWAY,
        "address_lookup.failed",
        &format!("{provider} could not be reached; type the address, or try again"),
    )
}

/// The member's text from `?text=`, when it may be sent.
fn typed(request: &Request<Vec<u8>>) -> Option<String> {
    let query = request.uri().query()?;
    let text = url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "text")
        .map(|(_, value)| value)?;
    sendable(&text)
}

/// The picked suggestion's own id from `?id=`, when it has one.
fn picked(request: &Request<Vec<u8>>) -> Option<String> {
    let query = request.uri().query()?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "id")
        .and_then(|(_, value)| whole_id(value.into_owned()))
}

/// `id` as it is, or `None` when it cannot be carried whole.
fn whole_id(id: String) -> Option<String> {
    let length = id.chars().count();
    ((1..=MOST_ID_CHARS).contains(&length) && !id.chars().any(char::is_control)).then_some(id)
}

/// `text` trimmed, when it is one a lookup may send.
fn sendable(text: &str) -> Option<String> {
    let text = text.trim();
    let length = text.chars().count();
    ((MIN_CHARS..=MAX_CHARS).contains(&length) && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

/// `value` trimmed, without control characters, cut to `most` characters;
/// `None` when nothing is left.
fn part(value: Option<String>, most: usize) -> Option<String> {
    let cleaned: String = value?
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let cut: String = cleaned.trim().chars().take(most).collect();
    let cut = cut.trim_end().to_owned();
    (!cut.is_empty()).then_some(cut)
}

fn suggestions(found: Vec<Suggestion>) -> Vec<Value> {
    found
        .into_iter()
        .filter_map(|suggestion| {
            let title = part(Some(suggestion.title), LINE_MAX)?;
            let subtitle = part(Some(suggestion.subtitle), LINE_MAX).unwrap_or_default();
            let mut answer = json!({"title": title, "subtitle": subtitle});
            if let Some(id) = suggestion.id.and_then(whole_id) {
                answer["id"] = json!(id);
            }
            Some(answer)
        })
        .take(MOST_SUGGESTIONS)
        .collect()
}

/// Countries that write the house number before the street.
const NUMBER_FIRST: [&str; 11] = [
    "AU", "CA", "FR", "GB", "IE", "IN", "NZ", "PH", "SG", "US", "ZA",
];

/// The street line as the country writes it: "Rua das Flores 12" in
/// Portugal, "12 Main Street" in the United States.
fn line1(street: Option<String>, number: Option<String>, country: Option<&str>) -> Option<String> {
    let line = match (street, number) {
        (Some(street), Some(number))
            if country.is_some_and(|code| NUMBER_FIRST.contains(&code)) =>
        {
            format!("{number} {street}")
        }
        (Some(street), Some(number)) => format!("{street} {number}"),
        (Some(street), None) => street,
        // A number alone is no street line.
        (None, _) => return None,
    };
    part(Some(line), LINE_MAX)
}

/// A place's parts checked as untrusted data, in the shape the step
/// fills in; `None` when nothing usable is left.
fn checked(place: Place) -> Option<Value> {
    let country = place
        .country
        .map(|code| code.trim().to_ascii_uppercase())
        .filter(|code| is_country(code));
    let street = part(place.street, LINE_MAX);
    let number = part(place.number, LINE_MAX);
    let line1 = line1(street.clone(), number.clone(), country.as_deref());
    let postcode = part(place.postcode, POSTCODE_MAX);
    let locality = part(place.locality, LOCALITY_MAX);
    let region = part(place.region, LOCALITY_MAX);
    let (latitude, longitude) = match (place.latitude, place.longitude) {
        (Some(latitude), Some(longitude))
            if latitude.is_finite()
                && longitude.is_finite()
                && (-90.0..=90.0).contains(&latitude)
                && (-180.0..=180.0).contains(&longitude) =>
        {
            (Some(latitude), Some(longitude))
        }
        _ => (None, None),
    };
    if line1.is_none() && postcode.is_none() && locality.is_none() {
        return None;
    }
    Some(json!({
        "line1": line1,
        "street": street,
        "number": number,
        "postcode": postcode,
        "locality": locality,
        "region": region,
        "country": country,
        "latitude": latitude,
        "longitude": longitude,
        "business": place.business,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        suggestions: Vec<Suggestion>,
        place: Option<Place>,
        asked: Mutex<Vec<String>>,
        /// The hint each suggestion was asked for with.
        near: Mutex<Vec<Option<Near>>>,
        /// It never answers.
        silent: bool,
        /// What stands in the way of every lookup now.
        trouble: Mutex<Option<Trouble>>,
    }

    impl Fake {
        fn answers(&self) -> Result<(), PlacesError> {
            match *self.trouble.lock().expect("trouble") {
                None => Ok(()),
                Some(trouble) => Err(PlacesError {
                    trouble,
                    message: "no".into(),
                }),
            }
        }
    }

    #[async_trait::async_trait]
    impl AddressSource for Fake {
        fn engine(&self) -> crate::address_engines::Engine {
            crate::address_engines::Engine {
                id: "some-maps",
                name: "Some Maps",
                company: "Some Company",
                lists_numbers: false,
                needs_connection: true,
                hint: crate::address_engines::Hint::Country,
            }
        }
        async fn suggest(
            &self,
            text: &str,
            near: Option<Near>,
        ) -> Result<Vec<Suggestion>, PlacesError> {
            self.near.lock().expect("near").push(near);
            self.asked.lock().expect("asked").push(text.to_owned());
            if self.silent {
                std::future::pending::<()>().await;
            }
            self.answers()?;
            Ok(self.suggestions.clone())
        }
        async fn find(&self, text: &str, _id: Option<&str>) -> Result<Option<Place>, PlacesError> {
            self.asked.lock().expect("asked").push(text.to_owned());
            if self.silent {
                std::future::pending::<()>().await;
            }
            self.answers()?;
            Ok(self.place.clone())
        }
    }

    struct On;
    #[async_trait::async_trait]
    impl LookupSwitch for On {
        async fn decision(&self, _: Country) -> Decision {
            Decision::On { country: None }
        }
    }

    /// The open workspace's settings: `None` is no workspace open.
    struct Settings(Mutex<Option<platform_objects::WorkspaceSettings>>);
    #[async_trait::async_trait]
    impl OpenSettings for Settings {
        async fn settings(&self) -> Option<platform_objects::WorkspaceSettings> {
            self.0.lock().expect("settings").clone()
        }
    }

    fn fake() -> Arc<Fake> {
        Arc::new(some_maps())
    }

    fn some_maps() -> Fake {
        Fake {
            suggestions: vec![Suggestion {
                title: "Rua das Flores 12".into(),
                subtitle: "1200-195 Lisboa, Portugal".into(),
                id: None,
            }],
            place: Some(Place {
                street: Some("Rua das Flores".into()),
                number: Some("12".into()),
                postcode: Some("1200-195".into()),
                locality: Some("Lisboa".into()),
                region: Some("Lisboa".into()),
                country: Some("pt".into()),
                latitude: Some(38.7101),
                longitude: Some(-9.1427),
                business: false,
            }),
            asked: Mutex::new(Vec::new()),
            near: Mutex::new(Vec::new()),
            trouble: Mutex::new(None),
            silent: false,
        }
    }

    fn get(uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Vec::new())
            .expect("request")
    }

    async fn answer(lookups: &Arc<Lookups>, uri: &str) -> (StatusCode, Value) {
        let response = lookups.respond(&get(uri)).await;
        let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (response.status(), body)
    }

    fn lookups(source: Arc<Fake>, switch: Arc<dyn LookupSwitch>, limits: Limits) -> Arc<Lookups> {
        Arc::new(Lookups::new(Some(source), switch, limits, None))
    }

    #[tokio::test]
    async fn lookup_stays_off_while_the_switch_is_off() {
        let source = fake();
        let off = lookups(source.clone(), Arc::new(Off), Limits::DEFAULT);
        let (status, body) = answer(&off, LOOKUP_PATH).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["available"], json!(true));
        assert_eq!(body["on"], json!(false));
        assert_eq!(body["provider"], json!("Some Maps"));
        let (status, body) = answer(
            &off,
            "/api/device/address-lookup/suggestions?text=Rua%20das",
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["code"], json!("address_lookup.off"));
        assert!(
            source.asked.lock().expect("asked").is_empty(),
            "nothing sent"
        );

        // A device with no maps never offers it.
        let none = Arc::new(Lookups::none());
        let (_, body) = answer(&none, LOOKUP_PATH).await;
        assert_eq!(
            body,
            json!({"available": false, "on": false, "lists": null})
        );
        let (status, body) = answer(&none, "/api/device/address-lookup/place?text=Rua%20das").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["code"], json!("address_lookup.unavailable"));
    }

    #[tokio::test]
    async fn the_open_workspaces_setting_for_the_platform_turns_it_off() {
        let source = fake();
        let settings = Arc::new(Settings(Mutex::new(None)));
        let switch = Arc::new(WorkspaceSwitch::new(settings.clone(), "ios"));
        let lookups = lookups(source.clone(), switch, Limits::DEFAULT);
        let read = |body: &Value| body["on"].as_bool().expect("on");
        let suggest = "/api/device/address-lookup/suggestions?text=Rua%20das";
        let set = |lookup: Option<platform_objects::AddressLookup>| {
            *settings.0.lock().expect("settings") =
                lookup.map(|address_lookup| platform_objects::WorkspaceSettings {
                    address_lookup,
                    ..platform_objects::WorkspaceSettings::default()
                });
        };
        let ios = |decision: Option<bool>| platform_objects::AddressLookup {
            ios: decision,
            ..platform_objects::AddressLookup::default()
        };

        // No workspace open: off.
        let (_, body) = answer(&lookups, LOOKUP_PATH).await;
        assert!(!read(&body));
        assert_eq!(answer(&lookups, suggest).await.0, StatusCode::FORBIDDEN);
        // Another platform turned off is not this one.
        set(Some(platform_objects::AddressLookup {
            web: Some(false),
            android: Some(false),
            ..platform_objects::AddressLookup::default()
        }));
        let (_, body) = answer(&lookups, LOOKUP_PATH).await;
        assert!(read(&body));
        // Turned off: read afresh, so it applies at once.
        set(Some(ios(Some(false))));
        let (_, body) = answer(&lookups, LOOKUP_PATH).await;
        assert!(!read(&body));
        let (status, body) = answer(&lookups, suggest).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["code"], json!("address_lookup.off"));
        assert!(
            source.asked.lock().expect("asked").is_empty(),
            "nothing sent"
        );
        // The workspace's default: on.
        set(Some(platform_objects::AddressLookup::default()));
        let (_, body) = answer(&lookups, LOOKUP_PATH).await;
        assert!(read(&body));
        assert_eq!(answer(&lookups, suggest).await.0, StatusCode::OK);
        assert_eq!(*source.asked.lock().expect("asked"), ["Rua das"]);
        // Turned on is on too, and off again at once.
        set(Some(ios(Some(true))));
        assert_eq!(answer(&lookups, suggest).await.0, StatusCode::OK);
        set(Some(ios(Some(false))));
        assert_eq!(answer(&lookups, suggest).await.0, StatusCode::FORBIDDEN);
    }

    /// Suggestions look in the workspace's country first; the country is
    /// the one it chose, and nothing else asks with one.
    #[tokio::test]
    async fn only_suggestions_go_with_the_workspaces_country() {
        let source = fake();
        let settings = Arc::new(Settings(Mutex::new(None)));
        let switch = Arc::new(WorkspaceSwitch::new(settings.clone(), "ios"));
        let limits = Limits {
            per_second: 100,
            ..Limits::DEFAULT
        };
        let lookups = lookups(source.clone(), switch, limits);
        let suggest = "/api/device/address-lookup/suggestions?text=Rua%20Garrett%2073";
        let zone = |zone: Option<&str>| {
            *settings.0.lock().expect("settings") = Some(platform_objects::WorkspaceSettings {
                time_zone: zone.map(str::to_owned),
                ..platform_objects::WorkspaceSettings::default()
            });
        };
        let region = crate::country_region::region;
        let portugal = Some(Near {
            country: "PT",
            region: region("PT"),
        });
        assert!(region("PT").is_some() && region("JP").is_none());
        let japan = Some(Near {
            country: "JP",
            region: None,
        });
        // None chosen, though this machine has a zone of its own, and a
        // zone of no country: nothing is sent.
        for (chosen, sent) in [
            (Some("Europe/Lisbon"), portugal),
            (None, None),
            (Some("UTC"), None),
            (Some("Asia/Tokyo"), japan),
            (Some("Atlantic/Azores"), portugal),
        ] {
            zone(chosen);
            // What the page asks for makes no difference.
            for uri in [
                suggest.to_owned(),
                format!("{suggest}&region=FR&country=FR"),
            ] {
                let (status, body) = answer(&lookups, &uri).await;
                assert_eq!(status, StatusCode::OK);
                assert!(body.get("region").is_none() && body.get("country").is_none());
                assert_eq!(source.near.lock().expect("near").pop(), Some(sent));
            }
        }
        // The text goes as it was typed: the country is not added to it.
        let asked = source.asked.lock().expect("asked").clone();
        assert!(asked.iter().all(|text| text == "Rua Garrett 73"));
        // Neither the picked address nor the map's positions take a region.
        zone(Some("Europe/Lisbon"));
        source.near.lock().expect("near").clear();
        answer(
            &lookups,
            "/api/device/address-lookup/place?text=Rua+Garrett",
        )
        .await;
        let positions = Positions::over(&lookups, "ios").expect("maps");
        assert!(positions.find("Rua Garrett 45").await.is_ok());
        assert!(source.near.lock().expect("near").is_empty());
    }

    struct SetTo(Mutex<Option<&'static str>>, Mutex<u32>);
    #[async_trait::async_trait]
    impl DeviceRegion for SetTo {
        async fn region(&self) -> Option<String> {
            *self.1.lock().expect("reads") += 1;
            self.0.lock().expect("region").map(str::to_owned)
        }
    }

    /// The lists of places are of the same country, and are there with the
    /// maps turned off too: nothing is sent for them.
    #[tokio::test]
    async fn the_lists_country_does_not_ask_whether_lookup_is_on() {
        let settings = Arc::new(Settings(Mutex::new(None)));
        let region = Arc::new(SetTo(Mutex::new(Some("PT")), Mutex::new(0)));
        let switch = WorkspaceSwitch::new(settings.clone(), "ios").with_region(region);
        // No workspace is open.
        assert_eq!(switch.country().await, None);
        for (zone, country) in [
            (None, Some("PT")),
            (Some("Europe/London"), Some("GB")),
            (Some("UTC"), None),
        ] {
            let mut chosen = platform_objects::WorkspaceSettings {
                time_zone: zone.map(str::to_owned),
                ..platform_objects::WorkspaceSettings::default()
            };
            chosen.address_lookup.ios = Some(false);
            *settings.0.lock().expect("settings") = Some(chosen);
            assert_eq!(switch.decision(Country::Wanted).await, Decision::Off);
            assert_eq!(switch.country().await, country, "{zone:?}");
        }
    }

    /// The country the phone is set to stands in for a zone not chosen, and
    /// only for that.
    #[tokio::test]
    async fn the_devices_region_is_used_only_while_no_time_zone_is_chosen() {
        let source = fake();
        let settings = Arc::new(Settings(Mutex::new(None)));
        let region = Arc::new(SetTo(Mutex::new(None), Mutex::new(0)));
        let switch = WorkspaceSwitch::new(settings.clone(), "ios").with_region(region.clone());
        let limits = Limits {
            per_second: 100,
            ..Limits::DEFAULT
        };
        let lookups = lookups(source.clone(), Arc::new(switch), limits);
        let suggest = "/api/device/address-lookup/suggestions?text=Rua%20Garrett%2073";
        for (zone, set_to, used) in [
            (None, Some("PT"), Some("PT")),
            // A chosen zone comes first, one of no country too.
            (Some("Europe/London"), Some("PT"), Some("GB")),
            (Some("UTC"), Some("PT"), None),
            // A phone set to no country, or to the world.
            (None, None, None),
            (None, Some("001"), None),
        ] {
            let chosen = platform_objects::WorkspaceSettings {
                time_zone: zone.map(str::to_owned),
                ..platform_objects::WorkspaceSettings::default()
            };
            *settings.0.lock().expect("settings") = Some(chosen.clone());
            *region.0.lock().expect("region") = set_to;
            *region.1.lock().expect("reads") = 0;
            assert_eq!(answer(&lookups, suggest).await.0, StatusCode::OK);
            let near = source.near.lock().expect("near").pop().expect("asked");
            assert_eq!(near.map(|near| near.country), used, "{zone:?} {set_to:?}");
            assert_eq!(
                *region.1.lock().expect("reads"),
                u32::from(zone.is_none()),
                "not even read under a chosen zone"
            );
            let body = answer(&lookups, LOOKUP_PATH).await.1;
            assert_eq!(body["countryUsed"], json!(used.is_some()));
            // The workspace's settings stay as they were.
            assert_eq!(*settings.0.lock().expect("settings"), Some(chosen));
        }
        // One address is asked for without a country, so none is read.
        *settings.0.lock().expect("settings") = Some(Default::default());
        *region.1.lock().expect("reads") = 0;
        let place = "/api/device/address-lookup/place?text=Rua%20Garrett%2073";
        assert_eq!(answer(&lookups, place).await.0, StatusCode::OK);
        let positions = Positions::over(&lookups, "ios").expect("maps");
        assert!(positions.find("Rua Garrett 73, Lisboa").await.is_ok());
        assert_eq!(*region.1.lock().expect("reads"), 0, "only suggestions");
        // Off, or with no workspace open, it is not read either, and
        // nothing is asked.
        let off = platform_objects::WorkspaceSettings {
            address_lookup: platform_objects::AddressLookup {
                ios: Some(false),
                ..Default::default()
            },
            ..Default::default()
        };
        source.asked.lock().expect("asked").clear();
        for none in [Some(off), None] {
            *settings.0.lock().expect("settings") = none;
            for uri in [suggest, place] {
                let (status, body) = answer(&lookups, uri).await;
                assert_eq!(status, StatusCode::FORBIDDEN);
                assert_eq!(body["code"], json!("address_lookup.off"));
            }
            let body = answer(&lookups, LOOKUP_PATH).await.1;
            assert_eq!(
                (&body["on"], &body["countryUsed"]),
                (&json!(false), &json!(false))
            );
        }
        assert!(source.asked.lock().expect("asked").is_empty());
        assert_eq!(*region.1.lock().expect("reads"), 0);
    }

    #[test]
    fn a_street_without_a_number_says_so() {
        let street = |number: Option<&str>| {
            checked(Place {
                street: Some("Rua Garrett".into()),
                number: number.map(str::to_owned),
                locality: Some("Lisboa".into()),
                ..Place::default()
            })
            .expect("a street")
        };
        assert_eq!(street(None)["street"], json!("Rua Garrett"));
        // A blank number is none.
        assert_eq!(street(None)["number"], Value::Null);
        assert_eq!(street(Some(" \u{0} "))["number"], Value::Null);
        assert_eq!(street(Some("73"))["number"], json!("73"));
    }

    /// An engine that never answers is given up on, and the call dropped.
    #[tokio::test]
    async fn an_engine_may_not_take_for_ever() {
        let silent = Fake {
            silent: true,
            ..some_maps()
        };
        let mut on = Lookups::new(Some(Arc::new(silent)), Arc::new(On), Limits::DEFAULT, None);
        on.within = Duration::from_millis(20);
        let on = Arc::new(on);
        let (status, body) = answer(&on, "/api/device/address-lookup/place?text=Rua+Garrett").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["code"], json!("address_lookup.failed"));
        let positions = Positions::over(&on, "ios").expect("maps");
        let find = positions.find("Rua Garrett 45").await;
        assert_eq!(find, Err(NotLookedUp::Unreachable));
    }

    #[tokio::test]
    async fn only_typed_text_of_three_characters_or_more_is_sent() {
        let source = fake();
        let on = lookups(source.clone(), Arc::new(On), Limits::DEFAULT);
        let long = "a".repeat(MAX_CHARS + 1);
        for uri in [
            "/api/device/address-lookup/suggestions".to_owned(),
            "/api/device/address-lookup/suggestions?text=Ru".to_owned(),
            "/api/device/address-lookup/suggestions?text=%20%20Ru%20%20".to_owned(),
            "/api/device/address-lookup/suggestions?text=Rua%0Adas".to_owned(),
            format!("/api/device/address-lookup/suggestions?text={long}"),
        ] {
            let (status, body) = answer(&on, &uri).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(body["code"], json!("address_lookup.text_invalid"));
        }
        assert!(source.asked.lock().expect("asked").is_empty());
        let (status, body) = answer(
            &on,
            "/api/device/address-lookup/suggestions?text=%20Rua%20das%20",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body,
            json!({"suggestions": [{"title": "Rua das Flores 12", "subtitle": "1200-195 Lisboa, Portugal"}], "provider": "Some Maps"})
        );
        assert_eq!(*source.asked.lock().expect("asked"), ["Rua das"]);
        // Writes are refused.
        let response = on
            .respond(
                &Request::builder()
                    .method(Method::POST)
                    .uri(SUGGESTIONS_PATH)
                    .body(Vec::new())
                    .expect("request"),
            )
            .await;
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn a_place_is_checked_and_its_line_composed() {
        let on = lookups(fake(), Arc::new(On), Limits::DEFAULT);
        let (status, body) = answer(
            &on,
            "/api/device/address-lookup/place?text=Rua%20das%20Flores%2012",
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["place"],
            json!({
                "line1": "Rua das Flores 12", "street": "Rua das Flores", "number": "12",
                "postcode": "1200-195", "locality": "Lisboa",
                "region": "Lisboa", "country": "PT", "latitude": 38.7101, "longitude": -9.1427,
                "business": false
            })
        );
    }

    #[test]
    fn results_are_untrusted() {
        let place = Place {
            street: Some(format!("  Main\u{0}Street{}", "x".repeat(LINE_MAX))),
            number: Some("12".into()),
            postcode: Some("9".repeat(POSTCODE_MAX + 5)),
            locality: Some("   ".into()),
            region: None,
            country: Some("XX".into()),
            latitude: Some(91.0),
            longitude: Some(0.0),
            business: true,
        };
        let checked = checked(place).expect("something usable");
        // No control characters, and every part within its limit.
        let line = checked["line1"].as_str().expect("line");
        assert!(line.starts_with("Main") && !line.contains('\u{0}'));
        assert_eq!(line.chars().count(), LINE_MAX);
        assert_eq!(
            checked["postcode"].as_str().map(str::len),
            Some(POSTCODE_MAX)
        );
        // A blank part is none, an unknown country none, and coordinates
        // out of range are dropped together.
        assert_eq!(checked["locality"], Value::Null);
        assert_eq!(checked["country"], Value::Null);
        assert_eq!(
            (checked["latitude"].clone(), checked["longitude"].clone()),
            (Value::Null, Value::Null)
        );
        assert_eq!(checked["business"], json!(true));
        // Nothing usable is no place.
        assert!(super::checked(Place {
            number: Some("12".into()),
            country: Some("PT".into()),
            ..Place::default()
        })
        .is_none());
        assert!(super::checked(Place {
            latitude: Some(f64::NAN),
            ..Place::default()
        })
        .is_none());
    }

    #[test]
    fn the_street_line_follows_the_country() {
        let line = |country| line1(Some("Main Street".into()), Some("12".into()), country);
        assert_eq!(line(Some("US")).as_deref(), Some("12 Main Street"));
        assert_eq!(line(Some("PT")).as_deref(), Some("Main Street 12"));
        assert_eq!(line(None).as_deref(), Some("Main Street 12"));
        assert_eq!(
            line1(Some("Rua Augusta".into()), None, Some("PT")).as_deref(),
            Some("Rua Augusta")
        );
        assert_eq!(line1(None, Some("12".into()), Some("PT")), None);
    }

    #[test]
    fn lookups_are_paced_and_capped_each_day() {
        let limits = Limits {
            daily_cap: 4,
            per_second: 2,
            pause_ms: 300,
        };
        let lookups = Lookups::new(Some(fake()), Arc::new(On), limits, None);
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).expect("day");
        let start = Instant::now();
        assert_eq!(lookups.admit(day, start), Ok(()));
        assert_eq!(lookups.admit(day, start), Ok(()));
        // A third within the same second waits.
        assert_eq!(
            lookups.admit(day, start + Duration::from_millis(500)),
            Err(Refusal::TooFast)
        );
        let later = start + Duration::from_secs(1);
        assert_eq!(lookups.admit(day, later), Ok(()));
        assert_eq!(lookups.admit(day, later), Ok(()));
        assert_eq!(lookups.remaining(day), 0);
        // The day's cap holds, however slowly.
        assert_eq!(
            lookups.admit(day, later + Duration::from_secs(60)),
            Err(Refusal::DailyLimit)
        );
        // A new day starts again.
        let tomorrow = day.succ_opt().expect("tomorrow");
        assert_eq!(lookups.remaining(tomorrow), 4);
        assert_eq!(
            lookups.admit(tomorrow, later + Duration::from_secs(120)),
            Ok(())
        );
    }

    #[test]
    fn the_count_for_today_survives_a_restart() {
        let directory = tempfile::tempdir().expect("directory");
        let file = directory.path().join("address-lookups.json");
        let limits = Limits {
            daily_cap: 2,
            ..Limits::DEFAULT
        };
        let today = Local::now().date_naive();
        let first = Lookups::new(Some(fake()), Arc::new(On), limits, Some(file.clone()));
        assert_eq!(first.admit(today, Instant::now()), Ok(()));
        assert_eq!(first.admit(today, Instant::now()), Ok(()));
        drop(first);
        let again = Lookups::new(Some(fake()), Arc::new(On), limits, Some(file.clone()));
        assert_eq!(again.remaining(today), 0);
        assert_eq!(again.admit(today, Instant::now()), Err(Refusal::DailyLimit));
        // A count from another day, or a damaged file, starts at zero.
        std::fs::write(&file, br#"{"day":"2020-01-01","lookups":2}"#).expect("old");
        let fresh = Lookups::new(Some(fake()), Arc::new(On), limits, Some(file.clone()));
        assert_eq!(fresh.remaining(today), 2);
        std::fs::write(&file, b"not json").expect("damaged");
        let fresh = Lookups::new(Some(fake()), Arc::new(On), limits, Some(file));
        assert_eq!(fresh.remaining(today), 2);
    }

    #[test]
    fn the_kept_count_matches_every_lookup_made_at_once() {
        let directory = tempfile::tempdir().expect("directory");
        let file = directory.path().join("address-lookups.json");
        let limits = Limits {
            daily_cap: 2_000,
            per_second: u32::MAX,
            pause_ms: 300,
        };
        let today = Local::now().date_naive();
        let lookups = Arc::new(Lookups::new(
            Some(fake()),
            Arc::new(On),
            limits,
            Some(file.clone()),
        ));
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Whenever it is read, the kept count is whole: a restart never
        // finds it half written and starts again from zero.
        let reader = {
            let (done, file) = (done.clone(), file.clone());
            std::thread::spawn(move || {
                let mut damaged = 0;
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    if let Ok(bytes) = std::fs::read(&file) {
                        if serde_json::from_slice::<Count>(&bytes).is_err() {
                            damaged += 1;
                        }
                    }
                }
                damaged
            })
        };
        let threads: Vec<_> = (0..16)
            .map(|_| {
                let lookups = lookups.clone();
                std::thread::spawn(move || {
                    for _ in 0..120 {
                        assert_eq!(lookups.admit(today, Instant::now()), Ok(()));
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().expect("thread");
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(reader.join().expect("reader"), 0, "a half-written count");
        // The last count kept is the last one made.
        let again = Lookups::new(Some(fake()), Arc::new(On), limits, Some(file));
        assert_eq!(again.remaining(today), 2_000 - 1_920);
    }

    #[test]
    fn limits_come_from_configuration_within_their_bounds() {
        assert_eq!(Limits::from_config(None), Limits::DEFAULT);
        assert_eq!(
            Limits::from_config(Some(
                &json!({"dailyCap": 500, "perSecond": 2, "pauseMs": 400})
            )),
            Limits {
                daily_cap: 500,
                per_second: 2,
                pause_ms: 400
            }
        );
        // Over the ceiling, under the floor or unreadable: the default.
        assert_eq!(
            Limits::from_config(Some(
                &json!({"dailyCap": 5000, "perSecond": 0, "pauseMs": "fast"})
            )),
            Limits::DEFAULT
        );
        assert_eq!(
            Limits::from_config(Some(&json!({"pauseMs": 50}))).pause_ms,
            Limits::DEFAULT.pause_ms
        );
    }

    /// Without a connection, or held back by the platform, nothing was
    /// looked up: it does not use the day's lookups up, typed or not.
    #[tokio::test]
    async fn only_what_was_sent_is_counted() {
        let source = fake();
        let on = lookups(source.clone(), Arc::new(On), Limits::DEFAULT);
        let positions = Positions::over(&on, "ios").expect("maps");
        let left = || on.remaining(Local::now().date_naive());
        let all = left();
        let set = |trouble| *source.trouble.lock().expect("trouble") = trouble;

        set(Some(Trouble::NotSent));
        let find = positions.find("Rua Garrett 45").await;
        assert_eq!(find, Err(NotLookedUp::Unreachable));
        let (status, body) = answer(&on, "/api/device/address-lookup/place?text=Rua+Garrett").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["code"], json!("address_lookup.failed"));
        assert_eq!(left(), all);

        tokio::time::sleep(Duration::from_millis(1_100)).await;
        set(Some(Trouble::NoAnswer));
        let find = positions.find("Rua Garrett 45").await;
        assert_eq!(find, Err(NotLookedUp::Unreachable));
        assert_eq!(left(), all - 1);
        set(Some(Trouble::Other));
        let find = positions.find("Rua Garrett 45").await;
        assert_eq!(find, Err(NotLookedUp::Failed));
        assert_eq!(left(), all - 2);
    }

    #[tokio::test]
    async fn positions_are_looked_up_under_the_same_switch_and_limits() {
        assert!(Positions::over(&Arc::new(Lookups::none()), "ios").is_none());
        let source = fake();
        let limits = Limits {
            daily_cap: 2,
            ..Limits::DEFAULT
        };
        let off = lookups(source.clone(), Arc::new(Off), limits);
        let positions = Positions::over(&off, "ios").expect("maps");
        assert_eq!(
            positions.find("Rua Garrett 45").await,
            Err(NotLookedUp::Off)
        );
        assert!(source.asked.lock().expect("asked").is_empty());

        let on = lookups(source.clone(), Arc::new(On), limits);
        let positions = Positions::over(&on, "ios").expect("maps");
        assert_eq!(positions.pause(), Duration::from_millis(300));
        let found = positions.find(" Rua Garrett 45 ").await.expect("answered");
        assert_eq!(found, source.place.clone().and_then(position));
        assert!(found.is_some());
        assert_eq!(*source.asked.lock().expect("asked"), ["Rua Garrett 45"]);
        // Too little to send finds nothing and is not counted.
        assert_eq!(positions.find("R").await, Ok(None));
        assert_eq!(on.remaining(Local::now().date_naive()), 1);
        // The member's own searches and these share the day's lookups.
        let (status, _) = answer(&on, "/api/device/address-lookup/place?text=Rua+Garrett").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            positions.find("Rua Garrett 45").await,
            Err(NotLookedUp::DailyLimit)
        );
    }
}
