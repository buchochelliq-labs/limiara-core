//! The map's routes (ADR 0041 §10) with a phone standing in for the native
//! half: it is handed numbers, words and places and never a record's id, a
//! drawing it refuses is handed again, the member's position is answered
//! as shown or not and never as a place, and a page loaded again ends the
//! map of the one before it.

use device_maps::{
    Draw, Locatable, Look, MapsError, Position, Route, RouteOutcome, RouteTo, Shown, State,
};
use device_shell::maps::{
    self, Maps, Surface, MAP_NEXT_PATH, MAP_PATH, MAP_POSITION_PATH, MAP_ROUTE_PATH, MAP_VIEW_PATH,
    MAP_WAYS_PATH,
};
use device_shell::{Asset, Shell};
use http::Request;
use platform_device::app::{
    AppSettings, Browser, Controller, LoopbackRedirects, MemoryVault, Services,
};
use platform_device::MemoryKeys;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PLUGIN: &str = "platform.fieldservice";
const VISIT: &str = "platform.fieldservice:visit";
const ADDRESS: &str = "platform.fieldservice:address";

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// A phone that records what it draws.
struct Phone {
    phone: bool,
    /// How long it keeps silent, once, before it fails to say what it can do.
    silent: Mutex<Option<Duration>>,
    answers: Shown,
    /// How many of the next drawings fail.
    failing: Mutex<usize>,
    drawn: Mutex<Vec<Draw>>,
    asked: Mutex<Vec<(u64, bool)>>,
    ways: Mutex<Vec<RouteTo>>,
    /// What happens while the phone's own question is on screen, and what
    /// the member answers.
    question: Mutex<Meanwhile>,
    why_not: Mutex<Option<RouteOutcome>>,
    /// What happens while the way is worked out.
    working: Mutex<Meanwhile>,
    /// How often a way under way was given up.
    ended: Mutex<usize>,
}

type Meanwhile = Option<Box<dyn FnOnce() + Send>>;

impl Phone {
    fn new(answers: Shown) -> Arc<Self> {
        Arc::new(Self {
            phone: true,
            silent: Mutex::new(None),
            answers,
            failing: Mutex::new(0),
            drawn: Mutex::new(Vec::new()),
            asked: Mutex::new(Vec::new()),
            ways: Mutex::new(Vec::new()),
            question: Mutex::new(None),
            why_not: Mutex::new(None),
            working: Mutex::new(None),
            ended: Mutex::new(0),
        })
    }
}

impl Surface for Phone {
    /// An engine of nobody's: nothing here may depend on whose it is.
    fn company(&self) -> &'static str {
        "Mapmakers"
    }

    fn state(&self) -> Result<State, MapsError> {
        let silent = self.silent.lock().expect("silent").take();
        if let Some(silent) = silent {
            std::thread::sleep(silent);
            return Err(MapsError::Platform("busy".into()));
        }
        Ok(State {
            available: self.phone,
        })
    }

    fn draw(&self, draw: &Draw) -> Result<(), MapsError> {
        let mut failing = self.failing.lock().expect("failing");
        if *failing > 0 {
            *failing -= 1;
            return Err(MapsError::Platform("busy".into()));
        }
        self.drawn.lock().expect("drawn").push(draw.clone());
        Ok(())
    }

    fn position(&self, map: u64, shown: bool) -> Result<Position, MapsError> {
        self.asked.lock().expect("asked").push((map, shown));
        Ok(Position {
            position: if shown { self.answers } else { Shown::Off },
        })
    }

    fn locatable(&self) -> Result<Locatable, MapsError> {
        let meanwhile = self.question.lock().expect("question").take();
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        Ok(Locatable {
            why_not: *self.why_not.lock().expect("answer"),
        })
    }

    fn end_way(&self) -> Result<(), MapsError> {
        *self.ended.lock().expect("ended") += 1;
        Ok(())
    }

    /// The first way is found, the second has lost its numbers, and the
    /// phone fails the third.
    fn route(&self, to: RouteTo) -> Result<Route, MapsError> {
        let meanwhile = self.working.lock().expect("working").take();
        if let Some(meanwhile) = meanwhile {
            meanwhile();
        }
        let mut ways = self.ways.lock().expect("ways");
        ways.push(to);
        let numbers = (ways.len() == 1).then_some((1093, 12_034));
        if ways.len() > 2 {
            return Err(MapsError::Platform("no way to 38.7106".into()));
        }
        Ok(Route {
            outcome: RouteOutcome::Found,
            seconds: numbers.map(|(seconds, _)| seconds),
            metres: numbers.map(|(_, metres)| metres),
        })
    }
}

fn controller(directory: &std::path::Path) -> Arc<Controller> {
    Controller::new(
        directory.join("workspaces"),
        AppSettings {
            redirect_uri: "http://127.0.0.1:47185/callback".into(),
            device_name: "Test".into(),
            platform: "ios".into(),
        },
        Services {
            vault: Arc::new(MemoryVault::default()),
            keys: Arc::new(MemoryKeys::new()),
            local_workspaces: Arc::new(platform_device::app::MemoryLocalWorkspaces::default()),
            local_keys: Arc::new(platform_device::app::MemoryLocalKeys::default()),
            backup_keys: Arc::new(platform_device::backup::MemoryBackupKeys::default()),
            backup_folders: Arc::new(platform_device::auto_backup::NoBackupFolders),
            browser: Arc::new(NoBrowser),
            redirects: Arc::new(
                LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
            ),
        },
    )
}

fn shell(directory: &std::path::Path, phone: Option<Arc<Phone>>) -> Shell {
    let assets = HashMap::from([
        (
            "/index.html".to_owned(),
            Asset {
                bytes: b"<div id=\"root\"></div>".to_vec(),
                mime_type: "text/html".into(),
            },
        ),
        (
            "/app.js".to_owned(),
            Asset {
                bytes: Vec::new(),
                mime_type: "text/javascript".into(),
            },
        ),
    ]);
    let shell = Shell::new(
        controller(directory),
        Arc::new(assets),
        directory.join("demonstration"),
    );
    match phone {
        Some(phone) => {
            // As the app starts the plugin: its grant, then what to draw.
            let handle = maps::declaration()
                .and_then(|declaration| shell.controller().grant(&declaration).map())
                .expect("granted");
            let surface: Arc<dyn Surface> = phone;
            tokio::spawn(maps::follow(handle, surface.clone()));
            shell.with_maps(Maps::new(surface))
        }
        None => shell,
    }
}

async fn call(shell: &Shell, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("limiara://localhost{path}"));
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let bytes = body
        .map(|body| serde_json::to_vec(&body).expect("body"))
        .unwrap_or_default();
    let response = shell.respond(request.body(bytes).expect("request")).await;
    (
        response.status().as_u16(),
        serde_json::from_slice(response.body()).unwrap_or(Value::Null),
    )
}

/// Waits until what the phone was last handed passes `check`.
async fn drawn(phone: &Phone, what: &str, check: impl Fn(&Draw) -> bool) -> Draw {
    for _ in 0..800 {
        let last = phone.drawn.lock().expect("drawn").last().cloned();
        if let Some(last) = last.filter(|last| check(last)) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("the phone was never handed {what}");
}

async fn open(shell: &Shell, name: &str) -> uuid::Uuid {
    shell
        .controller()
        .create_local_with(name, "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created")
        .id
}

/// A visit with a map position, through the bridge; answers its id.
async fn visit(shell: &Shell, workspace: uuid::Uuid) -> String {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let (status, job) = call(
        shell,
        "POST",
        &format!("{base}/platform.fieldservice:job/records"),
        Some(json!({"name": "Boiler job"})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let (status, visit) = call(
        shell,
        "POST",
        &format!("{base}/{VISIT}/records"),
        Some(json!({
            "name": "Boiler",
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:scheduled_start": chrono::Utc::now().to_rfc3339(),
            ADDRESS: {"line1": "Rua Garrett 45", "locality": "Lisboa", "country": "PT",
                      "latitude": 38.7106, "longitude": -9.1423},
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    visit["id"].as_str().expect("id").to_owned()
}

fn asking(visit: &str) -> Value {
    json!({
        "page": "p1",
        "object": VISIT,
        "address": ADDRESS,
        "pins": [{"record": visit, "look": "next", "detail": "10:30, Next"}],
    })
}

#[tokio::test]
async fn a_device_without_the_native_half_has_no_map() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path(), None);
    shell.controller().resume().await;
    open(&shell, "Tuga").await;
    assert_eq!(
        call(&shell, "GET", MAP_PATH, None).await,
        (
            200,
            json!({"available": false, "ways_allowed": false, "company": null})
        )
    );
    let (status, refused) = call(&shell, "POST", MAP_PATH, Some(asking("vis_1"))).await;
    assert_eq!(
        (status, &refused["code"]),
        (503, &json!("device.map_unavailable"))
    );
    shell.controller().shut_down().await;
}

/// Maps the shell may look saved addresses up in, which this never does.
struct NoLookups;

#[async_trait::async_trait]
impl platform_device::positions::PositionSource for NoLookups {
    fn platform(&self) -> &'static str {
        "ios"
    }

    fn pause(&self) -> Duration {
        Duration::from_millis(1)
    }

    async fn find(
        &self,
        _text: &str,
    ) -> Result<Option<platform_device::positions::Found>, platform_device::positions::NotLookedUp>
    {
        Ok(None)
    }
}

/// Somebody turns looking saved addresses up on or off.
async fn lookup(shell: &Shell, workspace: uuid::Uuid, on: bool) {
    let path = format!("/api/v1/workspaces/{workspace}/objects/workspace-settings");
    let (_, read) = call(shell, "GET", &path, None).await;
    let change = json!({"address_lookup": {"saved_ios": on}, "expected_version": read["version"]});
    let (status, changed) = call(shell, "PUT", &path, Some(change)).await;
    assert_eq!(status, 200, "{changed}");
}

/// The app with a visit on its map.
async fn on_the_way(directory: &std::path::Path, phone: &Arc<Phone>) -> (Shell, uuid::Uuid, Value) {
    let shell = shell(directory, Some(phone.clone()));
    let positions = shell.controller().local_services().positions().clone();
    positions.set_source(Arc::new(NoLookups));
    shell.controller().resume().await;
    let workspace = open(&shell, "Tuga").await;
    let visit = visit(&shell, workspace).await;
    let (_, shown) = call(&shell, "POST", MAP_PATH, Some(asking(&visit))).await;
    let asked = json!({"map": shown["map"], "record": visit});
    (shell, workspace, asked)
}

async fn route(shell: &Shell, asked: &Value) -> (u16, Value) {
    call(shell, "POST", MAP_ROUTE_PATH, Some(asked.clone())).await
}

async fn allow(shell: &Shell, allowed: bool) {
    let said = Some(json!({"allowed": allowed}));
    let (status, _) = call(shell, "PUT", MAP_WAYS_PATH, said).await;
    assert_eq!(status, 204);
}

#[tokio::test]
async fn the_way_to_a_record_is_answered_as_two_numbers_and_only_with_both_yeses() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Shown);
    let (shell, workspace, asked) = on_the_way(directory.path(), &phone).await;
    let map = asked["map"].as_u64().expect("a number");

    // Nobody decided, and then the member did not: the phone is asked
    // nothing, not even whether it may find itself.
    *phone.question.lock().expect("question") = Some(Box::new(|| ()));
    for code in ["device.map_lookup_off", "device.map_ways_not_allowed"] {
        let (status, refused) = route(&shell, &asked).await;
        assert_eq!((status, &refused["code"]), (409, &json!(code)));
        lookup(&shell, workspace, true).await;
    }
    assert!(phone.question.lock().expect("question").take().is_some());
    assert!(phone.ways.lock().expect("ways").is_empty());
    allow(&shell, true).await;
    assert_eq!(
        call(&shell, "GET", MAP_PATH, None).await,
        (
            200,
            json!({"available": true, "ways_allowed": true, "company": "Mapmakers"})
        )
    );
    let (status, refused) = call(&shell, "PUT", MAP_WAYS_PATH, Some(json!({}))).await;
    assert_eq!(
        (status, &refused["code"]),
        (400, &json!("device.map_invalid"))
    );

    // The member said no to the phone's own question.
    *phone.why_not.lock().expect("answer") = Some(RouteOutcome::Denied);
    assert_eq!(
        route(&shell, &asked).await,
        (200, json!({"outcome": "denied"}))
    );
    assert!(phone.ways.lock().expect("ways").is_empty());
    *phone.why_not.lock().expect("answer") = None;

    // No finer than what is shown.
    let before = chrono::Utc::now().timestamp();
    let (status, found) = route(&shell, &asked).await;
    let at = found["arrives_at"]
        .as_i64()
        .expect("about when they arrive");
    assert!((before + 1080..before + 1100).contains(&at), "{found}");
    assert_eq!(
        (status, found),
        (
            200,
            json!({"outcome": "found", "seconds": 1080, "metres": 12_000, "arrives_at": at})
        )
    );
    // The shell's to hold, and the same whoever reads it.
    let path = format!(
        "{MAP_ROUTE_PATH}?record={}",
        asked["record"].as_str().expect("id")
    );
    let held = json!({"arrival": {"arrives_at": at}});
    assert_eq!(call(&shell, "GET", &path, None).await, (200, held.clone()));
    assert_eq!(
        call(
            &shell,
            "GET",
            &format!("{MAP_ROUTE_PATH}?record=vis_other"),
            None
        )
        .await,
        (200, json!({"arrival": null}))
    );
    assert_eq!(call(&shell, "GET", MAP_ROUTE_PATH, None).await.0, 400);
    assert_eq!(
        *phone.ways.lock().expect("ways"),
        [RouteTo {
            map,
            latitude: 38.7106,
            longitude: -9.1423
        }]
    );
    // A way without numbers, and a phone that failed: no way, and never
    // the platform's own words.
    for _ in 0..2 {
        assert_eq!(
            route(&shell, &asked).await,
            (200, json!({"outcome": "failed"}))
        );
    }
    // Neither says anything of the way there was; the yes taken back does.
    assert_eq!(call(&shell, "GET", &path, None).await, (200, held));
    allow(&shell, false).await;
    assert_eq!(
        call(&shell, "GET", &path, None).await,
        (200, json!({"arrival": null}))
    );
    allow(&shell, true).await;
    for (body, status, code) in [
        (json!({"map": map}), 400, "device.map_invalid"),
        (
            json!({"map": map, "record": "vis_other"}),
            409,
            "device.map_no_pin",
        ),
        (
            json!({"map": map + 1, "record": asked["record"]}),
            410,
            "device.map_gone",
        ),
    ] {
        let (answered, refused) = route(&shell, &body).await;
        assert_eq!((answered, &refused["code"]), (status, &json!(code)));
    }
    shell.controller().shut_down().await;
}

/// The phone's question can stay on screen for minutes: what was taken back
/// meanwhile is not sent on an old yes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_allows_a_way_is_read_again_after_the_phones_question() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Shown);
    let (shell, workspace, asked) = on_the_way(directory.path(), &phone).await;
    lookup(&shell, workspace, true).await;
    allow(&shell, true).await;
    let runtime = tokio::runtime::Handle::current();

    let (on, app) = (runtime.clone(), shell.clone());
    *phone.question.lock().expect("question") = Some(Box::new(move || {
        on.block_on(lookup(&app, workspace, false))
    }));
    let (status, refused) = route(&shell, &asked).await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("device.map_lookup_off"))
    );
    lookup(&shell, workspace, true).await;

    let (on, app) = (runtime.clone(), shell.clone());
    *phone.question.lock().expect("question") =
        Some(Box::new(move || on.block_on(allow(&app, false))));
    let (status, refused) = route(&shell, &asked).await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("device.map_ways_not_allowed"))
    );
    // One the phone has not sent yet is given up with the yes.
    assert_eq!(*phone.ended.lock().expect("ended"), 1);
    allow(&shell, true).await;
    assert_eq!(*phone.ended.lock().expect("ended"), 1);

    // The records are read again: not a word about an address on no map.
    let app = shell.clone();
    *phone.question.lock().expect("question") = Some(Box::new(move || {
        app.controller().local_services().maps().plugins_changed();
    }));
    let later = route(&shell, &asked).await;
    assert_eq!(later, (200, json!({"outcome": "later"})));
    assert!(phone.ways.lock().expect("ways").is_empty());
    shell.controller().shut_down().await;
}

/// What was worked out for one address says nothing of another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_way_to_an_address_that_changed_meanwhile_has_no_arrival() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Shown);
    let (shell, workspace, asked) = on_the_way(directory.path(), &phone).await;
    lookup(&shell, workspace, true).await;
    allow(&shell, true).await;
    let record = asked["record"].as_str().expect("id").to_owned();
    let path = format!("/api/v1/workspaces/{workspace}/objects/{VISIT}/records/{record}");
    let (_, current) = call(&shell, "GET", &path, None).await;
    let moved = json!({"expected_version": current["version"],
        ADDRESS: {"line1": "Rua do Carmo 1", "locality": "Lisboa", "country": "PT",
                  "latitude": 38.7120, "longitude": -9.1400}});
    let (app, on) = (shell.clone(), tokio::runtime::Handle::current());
    *phone.working.lock().expect("working") = Some(Box::new(move || {
        let (status, _) = on.block_on(call(&app, "PATCH", &path, Some(moved)));
        assert_eq!(status, 200);
    }));
    let (status, found) = route(&shell, &asked).await;
    assert_eq!((status, &found["outcome"]), (200, &json!("found")));
    assert_eq!(found.get("arrives_at"), None, "{found}");
    let held = format!("{MAP_ROUTE_PATH}?record={record}");
    assert_eq!(
        call(&shell, "GET", &held, None).await,
        (200, json!({"arrival": null}))
    );
    shell.controller().shut_down().await;
}

/// An answer that comes after the page left is not told to the next one.
#[tokio::test]
async fn a_way_worked_out_for_a_map_that_ended_is_not_told() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Shown);
    let (shell, workspace, asked) = on_the_way(directory.path(), &phone).await;
    lookup(&shell, workspace, true).await;
    allow(&shell, true).await;
    let app = shell.clone();
    *phone.working.lock().expect("working") = Some(Box::new(move || {
        app.controller().local_services().maps().page_loaded();
    }));
    let (status, gone) = route(&shell, &asked).await;
    assert_eq!((status, &gone["code"]), (410, &json!("device.map_gone")));
    assert_eq!(phone.ways.lock().expect("ways").len(), 1);
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn maps_that_do_not_answer_are_not_taken_for_none() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Shown);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;
    open(&shell, "Tuga").await;
    // An error, then a silence longer than the shell waits.
    for silent in [Duration::ZERO, Duration::from_secs(5)] {
        *phone.silent.lock().expect("silent") = Some(silent);
        let asked = std::time::Instant::now();
        let (status, refused) = call(&shell, "GET", MAP_PATH, None).await;
        assert_eq!(
            (status, &refused["code"]),
            (503, &json!("device.map_unavailable"))
        );
        assert!(asked.elapsed() < Duration::from_millis(4500));
    }
    let (status, answered) = call(&shell, "GET", MAP_PATH, None).await;
    assert_eq!((status, &answered["available"]), (200, &json!(true)));
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn the_page_draws_moves_and_ends_a_map() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Shown);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;
    // No workspace open: no map.
    assert_eq!(
        call(&shell, "GET", MAP_PATH, None).await,
        (
            200,
            json!({"available": false, "ways_allowed": false, "company": null})
        )
    );
    let workspace = open(&shell, "Tuga").await;
    assert_eq!(
        call(&shell, "GET", MAP_PATH, None).await,
        (
            200,
            json!({"available": true, "ways_allowed": false, "company": "Mapmakers"})
        )
    );
    let visit = visit(&shell, workspace).await;
    let (status, shown) = call(&shell, "POST", MAP_PATH, Some(asking(&visit))).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["placed"], json!([visit]));
    let map = shown["map"].as_u64().expect("a number");

    let view = json!({
        "map": map,
        "turn": 1,
        "frame": {"x": 0, "y": 100.5, "width": 390, "height": 300},
        "covered": true,
        "selected": visit,
    });
    let (status, _) = call(&shell, "PUT", MAP_VIEW_PATH, Some(view)).await;
    assert_eq!(status, 204);
    let handed = drawn(&phone, "the view", |draw| {
        draw.drawing
            .as_ref()
            .is_some_and(|drawing| drawing.selected == Some(1))
    })
    .await;
    let written = serde_json::to_string(&handed).expect("json");
    assert!(!written.contains(&visit) && !written.contains("Garrett"));
    let drawing = handed.drawing.expect("a map");
    assert!(drawing.covered);
    assert_eq!((drawing.frame.y, drawing.frame.width), (100.5, 390.0));
    assert_eq!(drawing.pins[0].label, "1, Boiler, 10:30, Next");
    assert_eq!(drawing.pins[0].look, Look::Next);

    // The position is shown or not; where it is is never answered.
    assert_eq!(
        call(
            &shell,
            "POST",
            MAP_POSITION_PATH,
            Some(json!({"map": map, "shown": true}))
        )
        .await,
        (200, json!({"position": "shown"}))
    );
    let (status, gone) = call(
        &shell,
        "POST",
        MAP_POSITION_PATH,
        Some(json!({"map": map + 1, "shown": true})),
    )
    .await;
    assert_eq!((status, &gone["code"]), (410, &json!("device.map_gone")));
    assert_eq!(*phone.asked.lock().expect("asked"), [(map, true)]);

    // A request the phone could not draw, or that names no map.
    for (method, path, body) in [
        ("POST", MAP_PATH.to_owned(), Some(json!({"object": VISIT}))),
        (
            "PUT",
            MAP_VIEW_PATH.to_owned(),
            Some(
                json!({"map": map, "turn": 2, "frame": {"x": 0, "y": 0, "width": -1, "height": 1}}),
            ),
        ),
        ("GET", format!("{MAP_NEXT_PATH}?map={map}"), None),
        ("DELETE", MAP_PATH.to_owned(), None),
    ] {
        let (status, refused) = call(&shell, method, &path, body).await;
        assert_eq!(
            (status, &refused["code"]),
            (400, &json!("device.map_invalid")),
            "{method} {path}"
        );
    }

    // Ended while the phone is busy: the empty drawing is handed again
    // until it takes it, and a page waiting is told.
    *phone.failing.lock().expect("failing") = 2;
    let waiting = {
        let path = format!("{MAP_NEXT_PATH}?map={map}&after=99");
        let shell = shell.clone();
        tokio::spawn(async move { call(&shell, "GET", &path, None).await })
    };
    let (status, _) = call(&shell, "DELETE", &format!("{MAP_PATH}?page=p1"), None).await;
    assert_eq!(status, 204);
    drawn(&phone, "nothing", |draw| draw.drawing.is_none()).await;
    let (status, gone) = waiting.await.expect("ran");
    assert_eq!((status, &gone["code"]), (410, &json!("device.map_gone")));
    assert_eq!(*phone.failing.lock().expect("failing"), 0);

    // The word of a map that ended draws nothing again.
    let (status, gone) = call(&shell, "POST", MAP_PATH, Some(asking(&visit))).await;
    assert_eq!((status, &gone["code"]), (410, &json!("device.map_gone")));

    // A file of the page leaves the map; the page loaded again ends it.
    let mut again = asking(&visit);
    again["page"] = json!("p2");
    call(&shell, "POST", MAP_PATH, Some(again)).await;
    drawn(&phone, "a map", |draw| draw.drawing.is_some()).await;
    call(&shell, "GET", "/app.js", None).await;
    assert!(shell
        .controller()
        .local_services()
        .maps()
        .drawing()
        .is_some());
    call(&shell, "GET", "/o/platform.fieldservice:visit", None).await;
    drawn(&phone, "nothing", |draw| draw.drawing.is_none()).await;
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn a_member_who_refuses_their_position_is_told_so() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Shown::Denied);
    let shell = shell(directory.path(), Some(phone));
    shell.controller().resume().await;
    let workspace = open(&shell, "Tuga").await;
    let visit = visit(&shell, workspace).await;
    let (_, shown) = call(&shell, "POST", MAP_PATH, Some(asking(&visit))).await;
    assert_eq!(
        call(
            &shell,
            "POST",
            MAP_POSITION_PATH,
            Some(json!({"map": shown["map"], "shown": true}))
        )
        .await,
        (200, json!({"position": "denied"}))
    );
    shell.controller().shut_down().await;
}
