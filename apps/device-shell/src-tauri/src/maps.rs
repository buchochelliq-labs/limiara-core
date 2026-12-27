//! The phone's own map under a page of the app (ADR 0041 §10), for the web
//! shell, and the shell's half of the `device.map` capability.
//!
//! - `GET /api/device/map` answers `{"available", "ways_allowed",
//!   "company"}`: whether this device draws maps (only the iPhone app) and a
//!   workspace is open, whether the member said yes to the phone sending
//!   where it is for the ways they ask for, and who its maps send that to.
//! - `PUT /api/device/map/ways` with `{"allowed"}` keeps that yes, or takes
//!   it back, for this member and workspace on this device.
//! - `POST /api/device/map` draws records on it, by object, address field
//!   and id, each with how it looks and the words said beside its name.
//!   It answers the map's number, which every later request names, and
//!   the records that have a pin (`placed`), or why that is not known
//!   (`unread`). Records asked for with the same `page`, a word the page
//!   makes up, take the place of that map's.
//!   This opens the page's session, which stays open with no records and
//!   whatever a read answers: the page hears what changes until it ends it.
//! - `PUT /api/device/map/view` says which rectangle the page leaves free
//!   for the map, whether something covers it, and which record the page
//!   shows the details of. Of two that cross on the way, the one with the
//!   higher `turn` stays.
//! - `GET /api/device/map/next?map=&after=` waits up to 25 seconds for
//!   something to change after the change `after`: `200` with the same
//!   answer, and the record whose pin was tapped; or `204`.
//! - `POST /api/device/map/position` with `{"map", "shown"}` shows the
//!   member where they are, or hides it, and answers `shown`, `off` or
//!   `denied`. The position itself is never answered: it does not leave
//!   the phone's map.
//! - `POST /api/device/map/route` with `{"map", "record"}` draws the way by
//!   car from where the phone is to that record's pin, once, and answers
//!   `{"outcome", "seconds", "metres"}`: how long and how far, or why there
//!   is none. It is asked of the phone's maps only when somebody allowed
//!   saved addresses to be looked up (`409 device.map_lookup_off`
//!   otherwise) and the member said yes (`409 device.map_ways_not_allowed`),
//!   to one record in each showing and only so often. The first time the
//!   phone asks the member for their position; both are read again after
//!   it. The numbers are no finer than what is shown, and where the way
//!   starts is never answered. One found also answers `arrives_at`,
//!   in seconds since the Unix epoch: about when the member arrives, which
//!   the shell holds in memory; not for a way of more than 12 hours.
//! - `GET /api/device/map/route?record=` answers `{"arrival"}`: `null`, or
//!   `{"arrives_at"}` as the shell holds it for the record now. The lock
//!   screen's is the same one ([`platform_device::activity`]).
//! - `DELETE /api/device/map?page=` ends it, also before its number is
//!   known, and voids a request to draw it that is still being read.
//!
//! The map ends by itself when the workspace closes, and when the page is
//! loaded again or, with the app in front, stops asking what changed. A request that names a map that ended answers
//! `410 device.map_gone`.
//!
//! The names and places are read in the shell, as the member
//! ([`platform_device::maps`]); the page never sends or receives one, and
//! the phone is handed only what it draws ([`handed`]).

use device_maps::{
    Draw, Locatable, MapsError, Position, Route, RouteOutcome, RouteTo, Shown, State,
};
use http::{Method, Request, Response, StatusCode};
use platform_device::activity::{ActivityService, Arrival};
use platform_device::app::Controller;
use platform_device::capabilities::{CapabilityError, PluginDeclaration};
use platform_device::maps::{
    Drawing, MapError, MapHandle, MapRequest, MapService, MapView, PinLook, PositionEnd,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

/// Whether there is a map, and drawing on it.
pub const MAP_PATH: &str = "/api/device/map";
/// Where the page leaves room for it.
pub const MAP_VIEW_PATH: &str = "/api/device/map/view";
/// What changed of it.
pub const MAP_NEXT_PATH: &str = "/api/device/map/next";
/// The member's own position on it.
pub const MAP_POSITION_PATH: &str = "/api/device/map/position";
/// The way to a record on it.
pub const MAP_ROUTE_PATH: &str = "/api/device/map/route";
/// The member's yes to ways from where they are.
pub const MAP_WAYS_PATH: &str = "/api/device/map/ways";

/// The longest the maps have to say whether they draw.
const STATE_WAIT: Duration = Duration::from_secs(3);
/// How long a request for the next change waits.
const NEXT_WAIT: Duration = Duration::from_secs(25);
/// The longest the phone's own question is waited for: it may stay on
/// screen for two minutes.
const ASK_WAIT: Duration = Duration::from_secs(130);
/// The longest a way is waited for: the phone's maps have twenty seconds.
const ROUTE_WAIT: Duration = Duration::from_secs(30);
/// The longest giving one up is waited for.
const END_WAIT: Duration = Duration::from_secs(5);
/// How long before a drawing the phone refused is handed to it again: a
/// map to clear is on screen meanwhile.
const RETRY_AFTER: Duration = Duration::from_secs(1);
/// The most bytes of a request: fifty records with their words.
const REQUEST_MAX: usize = 64 * 1024;

/// What the maps plugin declares: the map's pins and nothing else.
pub fn declaration() -> Result<PluginDeclaration, CapabilityError> {
    PluginDeclaration::new(device_maps::NAME, &["device.map"])
}

/// The device's maps, whichever engine they are: the phone's native half is
/// the first. The app picks one as it starts (`phone_maps` in `app`), and
/// nothing after that knows which. A route is asked for and answered in these
/// words only, and its line is drawn by the engine: it begins where the phone
/// is, so it is never answered. An error is only logged, by its code.
pub trait Surface: Send + Sync {
    /// The company the engine sends places to, as the member is told.
    fn company(&self) -> &'static str;
    fn state(&self) -> Result<State, MapsError>;
    fn draw(&self, draw: &Draw) -> Result<(), MapsError>;
    /// Asks the member, if the phone never did, and waits for them.
    fn position(&self, map: u64, shown: bool) -> Result<Position, MapsError>;
    /// Whether the phone may find itself for a way. Asks the member, if the
    /// phone never did, and waits for them.
    fn locatable(&self) -> Result<Locatable, MapsError>;
    /// Draws the way from where the phone is to `to`, while the phone shows
    /// that place, and waits for it.
    fn route(&self, to: RouteTo) -> Result<Route, MapsError>;
    /// Gives up the way being worked out, if any.
    fn end_way(&self) -> Result<(), MapsError>;
}

/// Passes what the phone reported on to the map's service.
pub fn heard(handle: &MapHandle, event: device_maps::Event) {
    use device_maps::Event;
    match event {
        Event::Tapped {
            map,
            revision,
            number,
        } => handle.tapped(map, revision, number),
        Event::Picture { map, missing } => handle.picture(map, missing),
        Event::Position { map, position } => match position {
            // Shown is the answer to a request, which is told by itself.
            Shown::Shown => {}
            Shown::Off => handle.position_ended(map, PositionEnd::Off),
            Shown::Denied => handle.position_ended(map, PositionEnd::Denied),
        },
        Event::Active { active } => handle.active(active),
    }
}

/// What the native half is handed: exactly what it draws.
pub fn handed(drawing: Option<&Drawing>) -> Draw {
    let look = |look| match look {
        PinLook::Next => device_maps::Look::Next,
        PinLook::Finished => device_maps::Look::Finished,
        PinLook::Stopped => device_maps::Look::Stopped,
        PinLook::Other => device_maps::Look::Other,
    };
    Draw {
        drawing: drawing.map(|drawing| device_maps::Drawing {
            map: drawing.map,
            revision: drawing.revision,
            pins: drawing
                .pins
                .iter()
                .map(|pin| device_maps::Pin {
                    number: pin.number,
                    label: pin.label.clone(),
                    look: look(pin.look),
                    latitude: pin.latitude,
                    longitude: pin.longitude,
                    beside: pin.beside,
                })
                .collect(),
            frame: device_maps::Frame {
                x: drawing.frame.x,
                y: drawing.frame.y,
                width: drawing.frame.width,
                height: drawing.frame.height,
            },
            covered: drawing.covered,
            selected: drawing.selected,
        }),
    }
}

/// Hands the phone what to draw each time it changes, until the app
/// closes. One the phone refused is handed again until it takes it or
/// there is a newer one: nothing to draw is what clears the map.
pub async fn follow(mut handle: MapHandle, surface: Arc<dyn Surface>) {
    let mut refused = None;
    loop {
        let draw = tokio::select! {
            changed = handle.changed() => match changed {
                Ok(drawing) => handed(drawing.as_ref()),
                Err(_) => return,
            },
            () = tokio::time::sleep(RETRY_AFTER), if refused.is_some() => {
                match refused.take() {
                    Some(last) => last,
                    None => continue,
                }
            }
        };
        let native = surface.clone();
        let given = draw.clone();
        refused = match tokio::task::spawn_blocking(move || native.draw(&given)).await {
            Ok(Ok(())) => None,
            Ok(Err(error)) => {
                eprintln!("the map could not be changed: {error}");
                Some(draw)
            }
            Err(_) => Some(draw),
        };
    }
}

#[derive(Debug, Deserialize)]
struct PlacedView {
    map: u64,
    turn: u64,
    #[serde(flatten)]
    view: MapView,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PositionAsked {
    map: u64,
    shown: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteAsked {
    map: u64,
    record: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WaysAsked {
    allowed: bool,
}

/// What the page is told of a way it asked for.
#[derive(Debug, Serialize)]
struct Answered {
    #[serde(flatten)]
    route: Route,
    /// About when the member arrives, for one found that the shell holds.
    #[serde(flatten)]
    arrival: Option<Arrival>,
}

impl Answered {
    fn none(why: RouteOutcome) -> Self {
        Self {
            route: Route::none(why),
            arrival: None,
        }
    }
}

/// The shell's map routes, and the phone's half when the device has it.
#[derive(Default)]
pub struct Maps {
    surface: Option<Arc<dyn Surface>>,
}

fn refused(error: MapError) -> Response<Vec<u8>> {
    let status = match error {
        MapError::NoWorkspace
        | MapError::LookupOff
        | MapError::NoPin
        | MapError::WaysNotAllowed
        | MapError::OtherRoute => StatusCode::CONFLICT,
        MapError::TooManyRoutes => StatusCode::TOO_MANY_REQUESTS,
        MapError::NotSaved => StatusCode::INTERNAL_SERVER_ERROR,
        MapError::Invalid => StatusCode::BAD_REQUEST,
        MapError::Gone => StatusCode::GONE,
    };
    crate::problem(status, error.code(), &error.to_string())
}

/// What the phone answered within `most`; its error is only logged, by code.
async fn waited<T: Send + 'static>(
    most: Duration,
    ask: impl FnOnce() -> Result<T, MapsError> + Send + 'static,
) -> Option<T> {
    match tokio::time::timeout(most, tokio::task::spawn_blocking(ask)).await {
        Ok(Ok(Ok(answer))) => Some(answer),
        Ok(Ok(Err(error))) => {
            eprintln!("the maps did not answer: {error}");
            None
        }
        Ok(Err(_)) | Err(_) => None,
    }
}

fn unavailable() -> Response<Vec<u8>> {
    crate::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "device.map_unavailable",
        "this device draws no map",
    )
}

/// The word `name` in `query`, which needs no decoding.
fn word<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    query?.split('&').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (key == name && !value.is_empty()).then_some(value)
    })
}

/// The number `name` in `query`.
fn number(query: Option<&str>, name: &str) -> Option<u64> {
    word(query, name)?.parse().ok()
}

impl Maps {
    /// The routes over the phone's half.
    pub fn new(surface: Arc<dyn Surface>) -> Self {
        Self {
            surface: Some(surface),
        }
    }

    /// Whether `path` is one of the map's.
    pub fn answers(path: &str) -> bool {
        matches!(
            path,
            MAP_PATH
                | MAP_VIEW_PATH
                | MAP_NEXT_PATH
                | MAP_POSITION_PATH
                | MAP_ROUTE_PATH
                | MAP_WAYS_PATH
        )
    }

    /// Answers one request to the routes.
    pub async fn respond(
        &self,
        controller: &Arc<Controller>,
        request: &Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let maps = controller.local_services().maps();
        let path = request.uri().path();
        if (request.method(), path) == (&Method::GET, MAP_PATH) {
            let available = if maps.is_open() {
                match self.draws().await {
                    Some(draws) => draws,
                    None => return unavailable(),
                }
            } else {
                false
            };
            let allowed = available && maps.ways_allowed();
            let company = self
                .surface
                .as_ref()
                .filter(|_| available)
                .map(|surface| surface.company());
            return crate::json_response(
                StatusCode::OK,
                &json!({"available": available, "ways_allowed": allowed, "company": company}),
            );
        }
        let Some(surface) = &self.surface else {
            return unavailable();
        };
        let body = request.body();
        if body.len() > REQUEST_MAX {
            return refused(MapError::Invalid);
        }
        let query = request.uri().query();
        let done = |answer: Result<(), MapError>| match answer {
            Ok(()) => crate::plain(StatusCode::NO_CONTENT),
            Err(error) => refused(error),
        };
        match (request.method(), path) {
            (&Method::POST, MAP_PATH) => {
                let Ok(asked) = serde_json::from_slice::<MapRequest>(body) else {
                    return refused(MapError::Invalid);
                };
                match maps.show(asked).await {
                    Ok(answer) => crate::json_response(StatusCode::OK, &json!(answer)),
                    Err(error) => refused(error),
                }
            }
            (&Method::DELETE, MAP_PATH) => match word(query, "page") {
                Some(page) => {
                    maps.hide(page);
                    crate::plain(StatusCode::NO_CONTENT)
                }
                None => refused(MapError::Invalid),
            },
            (&Method::PUT, MAP_VIEW_PATH) => {
                done(match serde_json::from_slice::<PlacedView>(body) {
                    Ok(PlacedView { map, turn, view }) => maps.view(map, turn, view),
                    Err(_) => Err(MapError::Invalid),
                })
            }
            (&Method::GET, MAP_NEXT_PATH) => {
                let (Some(map), Some(after)) = (number(query, "map"), number(query, "after"))
                else {
                    return refused(MapError::Invalid);
                };
                match maps.next(map, after, NEXT_WAIT).await {
                    Ok(Some(answer)) => crate::json_response(StatusCode::OK, &json!(answer)),
                    Ok(None) => crate::plain(StatusCode::NO_CONTENT),
                    Err(error) => refused(error),
                }
            }
            (&Method::POST, MAP_POSITION_PATH) => {
                let Ok(PositionAsked { map, shown }) = serde_json::from_slice(body) else {
                    return refused(MapError::Invalid);
                };
                if !maps.is_shown(map) {
                    return refused(MapError::Gone);
                }
                let native = surface.clone();
                let answered =
                    tokio::task::spawn_blocking(move || native.position(map, shown)).await;
                // The phone's question can stay on screen for long.
                if !maps.is_shown(map) {
                    return refused(MapError::Gone);
                }
                let position = match answered {
                    Ok(Ok(answer)) => match answer.position {
                        Shown::Shown => "shown",
                        Shown::Off => "off",
                        Shown::Denied => "denied",
                    },
                    Ok(Err(error)) => {
                        eprintln!("the position could not be shown: {error}");
                        return unavailable();
                    }
                    Err(_) => return unavailable(),
                };
                crate::json_response(StatusCode::OK, &json!({"position": position}))
            }
            (&Method::POST, MAP_ROUTE_PATH) => {
                let Ok(RouteAsked { map, record }) = serde_json::from_slice(body) else {
                    return refused(MapError::Invalid);
                };
                let activity = controller.local_services().activity();
                match Self::way(surface, maps, activity, map, &record).await {
                    Ok(way) => crate::json_response(StatusCode::OK, &json!(way)),
                    Err(error) => refused(error),
                }
            }
            (&Method::GET, MAP_ROUTE_PATH) => {
                let Some(record) = word(query, "record") else {
                    return refused(MapError::Invalid);
                };
                let activity = controller.local_services().activity();
                crate::json_response(
                    StatusCode::OK,
                    &json!({"arrival": activity.arrival(record).await}),
                )
            }
            (&Method::PUT, MAP_WAYS_PATH) => {
                let Ok(WaysAsked { allowed }) = serde_json::from_slice(body) else {
                    return refused(MapError::Invalid);
                };
                let kept = controller.allow_ways(allowed).await;
                if !allowed {
                    // One that waits to be drawn is not sent on the old yes.
                    let native = surface.clone();
                    let _ = waited(END_WAIT, move || native.end_way()).await;
                }
                done(kept)
            }
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    /// The way to `record` on the map `map`, or why there is none. What
    /// allows it is read before the member is asked for their position, and
    /// again after it, right before the phone sends it: the question can
    /// stay on screen for long. One found says about when the member
    /// arrives, which the shell holds from then on for whatever shows it.
    async fn way(
        surface: &Arc<dyn Surface>,
        maps: &MapService,
        activity: &ActivityService,
        map: u64,
        record: &str,
    ) -> Result<Answered, MapError> {
        maps.may_route(map, record).await?;
        let native = surface.clone();
        match waited(ASK_WAIT, move || native.locatable()).await {
            Some(Locatable { why_not: None }) => {}
            Some(Locatable { why_not: Some(why) }) => {
                return maps
                    .is_shown(map)
                    .then(|| Answered::none(why))
                    .ok_or(MapError::Gone)
            }
            None => return Ok(Answered::none(RouteOutcome::Failed)),
        }
        // Taken before the pin is, so the arrival is never of an address
        // newer than the place the phone is asked about.
        let Some((way, leads_to)) = maps.leads(map, record) else {
            return Ok(Answered::none(RouteOutcome::Later));
        };
        let to = match maps.route(map, record).await {
            Ok(to) => RouteTo {
                map: to.map,
                latitude: to.latitude,
                longitude: to.longitude,
            },
            // It had one before the question: it is being read again.
            Err(MapError::NoPin) => return Ok(Answered::none(RouteOutcome::Later)),
            Err(error) => return Err(error),
        };
        let native = surface.clone();
        let answered = waited(ROUTE_WAIT, move || native.route(to)).await;
        if !maps.is_shown(map) {
            return Err(MapError::Gone);
        }
        let route = answered.map_or(Route::none(RouteOutcome::Failed), Route::checked);
        let arrival = match route.seconds {
            Some(seconds) => {
                let still_asked = || maps.is_shown(map) && maps.ways_allowed();
                activity.arrives(way, leads_to, seconds, still_asked).await
            }
            None => None,
        };
        // The member took their yes back while it was worked out.
        if !maps.ways_allowed() {
            return Err(MapError::WaysNotAllowed);
        }
        Ok(Answered { route, arrival })
    }

    /// Whether the phone says it draws maps; `None` when it does not say
    /// within [`STATE_WAIT`], which is not a no.
    async fn draws(&self) -> Option<bool> {
        let Some(native) = self.surface.clone() else {
            return Some(false);
        };
        waited(STATE_WAIT, move || native.state())
            .await
            .map(|state| state.available)
    }
}
