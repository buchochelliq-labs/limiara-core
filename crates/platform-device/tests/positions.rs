//! Addresses without coordinates on the map and in the arrival prompt
//! (ADR 0046 §4.4, "As built"), through the real controller with maps
//! standing in for the phone's: what is looked up, when and how often, what
//! is kept in the workspace's encrypted file, and everything that deletes
//! it.

use axum::routing::post;
use chrono::{DateTime, Utc};
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LoopbackRedirects, MemoryLocalKeys,
    MemoryLocalWorkspaces, MemoryVault, Phase, ProfileMember, ProfileWorkspace, Services,
    SessionVault, StoredSession,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::maps::{
    Answer, AskedPin, MapError, MapHandle, MapRequest, MapService, PinLook, Unread, MAX_ROUTES,
    MAX_ROUTES_WITHIN,
};
use platform_device::positions::{Found, Missing, NotLookedUp, PositionSource, Timing};
use platform_device::{device_databases, MemoryKeys};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const ADDRESS: &str = "platform.fieldservice:address";
const START: &str = "platform.fieldservice:scheduled_start";
const MAPS: &str = "maps.settings.manage";
/// Longer than any burst waits before it is read.
const SETTLED: Duration = Duration::from_millis(900);

type MapsAnswer = Result<Option<Found>, NotLookedUp>;

/// The phone's maps: an answer for each text that holds a word, and what
/// was asked. Without an answer they fail, as without a connection.
#[derive(Default)]
struct Maps {
    answers: Mutex<Vec<(&'static str, MapsAnswer)>>,
    asked: Mutex<Vec<String>>,
    /// Holds every lookup until it is released.
    held: AtomicBool,
    running: Mutex<(usize, usize)>,
}

impl Maps {
    fn answer(&self, word: &'static str, answer: MapsAnswer) {
        let mut answers = self.answers.lock().expect("answers");
        answers.retain(|(other, _)| *other != word);
        answers.push((word, answer));
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }

    fn count(&self) -> usize {
        self.asked().len()
    }
}

#[async_trait::async_trait]
impl PositionSource for Maps {
    fn platform(&self) -> &'static str {
        "ios"
    }

    fn pause(&self) -> Duration {
        Duration::from_millis(5)
    }

    async fn find(&self, text: &str) -> Result<Option<Found>, NotLookedUp> {
        self.asked.lock().expect("asked").push(text.to_owned());
        {
            let mut running = self.running.lock().expect("running");
            running.0 += 1;
            running.1 = running.1.max(running.0);
        }
        while self.held.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        self.running.lock().expect("running").0 -= 1;
        let answers = self.answers.lock().expect("answers");
        let answer = answers.iter().find(|(word, _)| text.contains(word));
        answer.map_or(Err(NotLookedUp::Failed), |(_, answer)| answer.clone())
    }
}

/// A clock tests move.
#[derive(Clone)]
struct Clock(Arc<Mutex<DateTime<Utc>>>);

impl Clock {
    fn now() -> Self {
        Self(Arc::new(Mutex::new(Utc::now())))
    }

    fn move_on(&self, by: chrono::Duration) {
        *self.0.lock().expect("clock") += by;
    }

    fn timing(&self) -> Timing {
        let clock = self.0.clone();
        Timing {
            clock: Arc::new(move || *clock.lock().expect("clock")),
            ..Timing::default()
        }
    }
}

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Ok(())
    }
}

struct Phone {
    directory: tempfile::TempDir,
    vault: Arc<MemoryVault>,
    keys: Arc<MemoryKeys>,
    local_workspaces: Arc<MemoryLocalWorkspaces>,
    local_keys: Arc<MemoryLocalKeys>,
}

impl Phone {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().expect("dir"),
            vault: Arc::new(MemoryVault::default()),
            keys: Arc::new(MemoryKeys::new()),
            local_workspaces: Arc::new(MemoryLocalWorkspaces::default()),
            local_keys: Arc::new(MemoryLocalKeys::default()),
        }
    }

    /// The app launched.
    fn launch(&self) -> Arc<Controller> {
        Controller::new(
            self.directory.path(),
            AppSettings {
                redirect_uri: "http://127.0.0.1:47185/callback".into(),
                device_name: "Test".into(),
                platform: "ios".into(),
            },
            Services {
                vault: self.vault.clone(),
                keys: self.keys.clone(),
                local_workspaces: self.local_workspaces.clone(),
                local_keys: self.local_keys.clone(),
                backup_keys: Arc::new(platform_device::backup::MemoryBackupKeys::default()),
                backup_folders: Arc::new(platform_device::auto_backup::NoBackupFolders),
                browser: Arc::new(NoBrowser),
                redirects: Arc::new(
                    LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
                ),
            },
        )
    }
}

impl Phone {
    /// The app launched on a phone with `maps`, and in front.
    fn in_front(&self, maps: &Arc<Maps>, clock: &Clock) -> (Arc<Controller>, MapHandle) {
        let controller = self.launch();
        let positions = controller.local_services().positions();
        positions.set_source(maps.clone());
        positions.set_timing(clock.timing());
        let handle = controller
            .grant(&PluginDeclaration::new("maps", &["device.map"]).expect("declared"))
            .map()
            .expect("granted");
        handle.active(true);
        (controller, handle)
    }
}

fn street() -> Value {
    json!({"line1": "Travessa Penedo do Guincho", "postcode": "2560-496",
           "locality": "Silveira", "region": "Centro", "country": "PT"})
}

fn door() -> Value {
    json!({"line1": "Rua Garrett 45", "postcode": "1200-203", "locality": "Lisboa",
           "country": "PT"})
}

fn found(number: &str, name: &str, postcode: &str, locality: &str, latitude: f64) -> Found {
    Found {
        number: number.into(),
        street: name.into(),
        postcode: postcode.into(),
        locality: locality.into(),
        region: String::new(),
        country: "PT".into(),
        latitude,
        longitude: -9.3,
    }
}

/// Maps that know both addresses.
fn knowing() -> Arc<Maps> {
    let maps = Maps::default();
    let guincho = found(
        "",
        "Travessa Penedo do Guincho",
        "2560-496",
        "Silveira",
        39.13,
    );
    maps.answer("Guincho", Ok(Some(guincho)));
    let garrett = found("45", "Rua Garrett", "1200-203", "Lisboa", 38.71);
    maps.answer("Garrett", Ok(Some(garrett)));
    Arc::new(maps)
}

fn asking(page: &str, ids: &[&str]) -> MapRequest {
    MapRequest {
        page: page.to_owned(),
        object: VISIT.to_owned(),
        address: ADDRESS.to_owned(),
        pins: ids
            .iter()
            .map(|id| AskedPin {
                record: (*id).to_owned(),
                look: PinLook::Other,
                detail: "10:30".to_owned(),
            })
            .collect(),
        approximate: "approximate position".to_owned(),
        retry: false,
    }
}

fn id(record: &Value) -> &str {
    record["id"].as_str().expect("id")
}

fn service(controller: &Controller) -> MapService {
    controller.local_services().maps().clone()
}

/// What the page is told once `check` holds of it.
async fn told(maps: &MapService, first: Answer, check: impl Fn(&Answer) -> bool) -> Answer {
    let mut answer = first;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !check(&answer) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "last told {answer:?}"
        );
        let next = maps
            .next(answer.map, answer.change, Duration::from_secs(1))
            .await
            .expect("still open");
        if let Some(next) = next {
            answer = next;
        }
    }
    answer
}

/// Opens a map of `ids` and waits until all of them have a pin.
async fn pinned(maps: &MapService, ids: &[&str]) -> Answer {
    let page = Uuid::now_v7().to_string();
    let first = maps.show(asking(&page, ids)).await.expect("shown");
    told(maps, first, |answer| answer.placed.len() == ids.len()).await
}

/// The same, and leaves the map, which would look a changed address up anew.
async fn pinned_and_left(maps: &MapService, ids: &[&str]) {
    pinned(maps, ids).await;
    maps.page_loaded();
    // A read under way would still ask for what it finds missing.
    maps.drained().await;
}

async fn why(maps: &MapService, record: &str) -> Option<Missing> {
    let page = Uuid::now_v7().to_string();
    let answer = maps.show(asking(&page, &[record])).await.expect("shown");
    assert!(answer.unread.is_none(), "{answer:?}");
    answer.missing.get(record).copied()
}

async fn kept(controller: &Controller) -> usize {
    let positions = controller.local_services().positions();
    positions.kept().await.expect("open")
}

/// Waits until `count` answers are kept.
async fn keeps(controller: &Controller, count: usize) {
    for _ in 0..200 {
        if kept(controller).await == count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{} kept, not {count}", kept(controller).await);
}

async fn call(
    controller: &Controller,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let bridge = controller.bridge().expect("a workspace is open");
    let mut request = http::Request::builder().method(method).uri(path);
    let bytes = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            serde_json::to_vec(&body).expect("body")
        }
        None => Vec::new(),
    };
    let response = bridge.handle(request.body(bytes).expect("request")).await;
    let status = response.status().as_u16();
    // The shell says so after each write through the bridge.
    if method != "GET" && status < 300 {
        controller.local_change();
    }
    (
        status,
        serde_json::from_slice(response.body()).unwrap_or(Value::Null),
    )
}

/// A signed-in member's replica with a visit whose address has no
/// coordinates in it, as
/// a sync would have left it, and the member's session.
struct Replica {
    session: StoredSession,
    visit: String,
}

impl Replica {
    /// The replica's own engine over the same files, as `caller`: what a
    /// sync, or the member in the app, would have done to it.
    fn engine(
        &self,
        phone: &Phone,
        caller: ObjectCaller,
    ) -> (
        ObjectService,
        Arc<platform_storage::sqlite::SqliteTenantDatabases>,
    ) {
        let files = device_databases(phone.directory.path(), phone.keys.clone());
        let engine = ObjectService::new(Arc::new(SqliteObjectStore::new(files.clone())), caller);
        (engine, files)
    }

    fn member(&self) -> ObjectCaller {
        ObjectCaller::new(
            self.session.profile.workspace.id,
            self.session.profile.member.id,
            self.session.profile.member.permissions.clone(),
            Vec::new(),
        )
    }
}

fn field_service() -> plugin_contract::Manifest {
    plugin_contract::Manifest::parse_toml(include_str!(
        "../../../plugins/field-service/plugin.toml"
    ))
    .expect("field service manifest")
}

fn body(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().cloned().expect("object")
}

async fn replica(phone: &Phone, server: String) -> Replica {
    let workspace = Uuid::now_v7();
    let member = Uuid::now_v7();
    let permissions: BTreeSet<String> = [
        OBJECTS_MANAGE_PERMISSION,
        RECORDS_MODIFY_ALL_PERMISSION,
        MAPS,
    ]
    .map(str::to_owned)
    .into();
    let files = device_databases(phone.directory.path(), phone.keys.clone());
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
    let installer = ObjectService::new(
        store.clone(),
        ObjectCaller::plugin_installer(workspace, member, PLUGIN),
    );
    let context = || MutationContext::new(Uuid::now_v7());
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("installed");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("in service");
    let as_member = ObjectService::new(
        store,
        ObjectCaller::new(workspace, member, permissions.clone(), Vec::new()),
    );
    let job = as_member
        .create_record(JOB, &body(json!({"name": "Boiler job"})), context())
        .await
        .expect("job");
    let visit = as_member
        .create_record(
            VISIT,
            &body(json!({
                "name": "Boiler",
                "platform.fieldservice:job": job.public_id,
                START: Utc::now().to_rfc3339(),
                ADDRESS: street(),
            })),
            context(),
        )
        .await
        .expect("visit");
    files.close_all().await;
    let session = StoredSession {
        server,
        refresh_token: "refresh".into(),
        offline_limit_seconds: 3_600,
        profile: DeviceProfile {
            device_id: Uuid::now_v7(),
            member: ProfileMember {
                id: member,
                display_name: "Ada Lovelace".into(),
                email: None,
                permissions,
                roles: BTreeSet::new(),
                role_ids: Vec::new(),
            },
            workspace: ProfileWorkspace {
                id: workspace,
                name: "Analytical Engines".into(),
            },
        },
        assistant: Default::default(),
        energy: Default::default(),
        arrival: Default::default(),
        activity: Default::default(),
        reminders: Default::default(),
        ways_from_here: false,
    };
    phone.vault.save(&session).await.expect("saved");
    Replica {
        session,
        visit: visit.public_id,
    }
}

/// Turns the lookup of saved addresses on or off for the iPhone, or
/// undecided again.
async fn lookup(controller: &Controller, workspace: Uuid, on: Option<bool>) {
    decide(controller, workspace, json!({"saved_ios": on})).await;
}

async fn decide(controller: &Controller, workspace: Uuid, lookup: Value) {
    let path = format!("/api/v1/workspaces/{workspace}/objects/workspace-settings");
    let (_, read) = call(controller, "GET", &path, None).await;
    let change = json!({"address_lookup": lookup, "expected_version": read["version"]});
    let (status, changed) = call(controller, "PUT", &path, Some(change)).await;
    assert_eq!(status, 200, "{changed}");
}

/// A workspace on the phone only, with a yes to address lookup.
async fn local(controller: &Arc<Controller>) -> Uuid {
    controller.resume().await;
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    lookup(controller, local.id, Some(true)).await;
    local.id
}

async fn visit(controller: &Controller, workspace: Uuid, name: &str, address: Value) -> Value {
    visit_on(controller, workspace, name, address, Utc::now()).await
}

async fn visit_on(
    controller: &Controller,
    workspace: Uuid,
    name: &str,
    address: Value,
    starts: DateTime<Utc>,
) -> Value {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let job = Some(json!({"name": format!("Job for {name}")}));
    let (status, job) = call(controller, "POST", &format!("{base}/{JOB}/records"), job).await;
    assert_eq!(status, 201, "{job}");
    let visit = json!({
        "name": name,
        "platform.fieldservice:job": job["id"],
        START: starts.to_rfc3339(),
        ADDRESS: address,
    });
    let path = format!("{base}/{VISIT}/records");
    let (status, visit) = call(controller, "POST", &path, Some(visit)).await;
    assert_eq!(status, 201, "{visit}");
    visit
}

/// Changes `record` through the bridge.
async fn change(controller: &Controller, workspace: Uuid, record: &Value, values: Value) -> Value {
    let path = format!(
        "/api/v1/workspaces/{workspace}/objects/{VISIT}/records/{}",
        id(record)
    );
    let mut body = values;
    let (_, now) = call(controller, "GET", &path, None).await;
    body["expected_version"] = now["version"].clone();
    let (status, changed) = call(controller, "PATCH", &path, Some(body)).await;
    assert_eq!(status, 200, "{changed}");
    changed
}

/// The owner's report: an address picked from the address search has no
/// coordinates, and its visit no pin. It has one now, in a workspace that
/// lives on the phone only, once the member said yes; and only the phone's
/// own file knows where it is.
#[tokio::test]
async fn an_address_without_coordinates_is_looked_up_once_and_drawn() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    lookup(&controller, workspace, None).await;
    let first = visit(&controller, workspace, "Boiler", street()).await;
    let shown = service(&controller);

    // Nobody has decided: nothing is sent, and the page is told why.
    assert_eq!(why(&shown, id(&first)).await, Some(Missing::Undecided));
    lookup(&controller, workspace, Some(false)).await;
    assert_eq!(why(&shown, id(&first)).await, Some(Missing::Off));
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 0);

    lookup(&controller, workspace, Some(true)).await;
    maps.held.store(true, Ordering::SeqCst);
    assert_eq!(why(&shown, id(&first)).await, Some(Missing::Looking));
    maps.held.store(false, Ordering::SeqCst);
    let answer = pinned(&shown, &[id(&first)]).await;
    // The street, not the door: the pin says so, to the page and aloud.
    assert_eq!(answer.approximate, [id(&first)]);
    assert!(answer.missing.is_empty());
    let drawing = shown.drawing().expect("drawn");
    assert_eq!(drawing.pins[0].latitude, 39.13);
    assert_eq!(
        drawing.pins[0].label,
        "1, Boiler, 10:30, approximate position"
    );
    assert_eq!(
        maps.asked(),
        ["Travessa Penedo do Guincho, 2560-496 Silveira, Centro, PT"]
    );
    // The page is never told where.
    let told = serde_json::to_string(&answer).expect("json");
    assert!(!told.contains("39.13"), "{told}");

    // Another visit there, and the same map again: nothing more is asked.
    let second = visit(&controller, workspace, "Radiator", street()).await;
    pinned(&shown, &[id(&first), id(&second)]).await;
    assert_eq!(maps.count(), 1);

    // The record is as it was, on the phone and in what it exports.
    let path = format!(
        "/api/v1/workspaces/{workspace}/objects/{VISIT}/records/{}",
        id(&first)
    );
    let (_, read) = call(&controller, "GET", &path, None).await;
    assert_eq!(read["version"], first["version"]);
    assert_eq!(read[ADDRESS], first[ADDRESS]);
    let (_, history) = call(&controller, "GET", &format!("{path}/history"), None).await;
    assert!(!history.to_string().contains("39.13"));

    // The next launch, without a connection, draws it from what is kept.
    controller.shut_down().await;
    let offline = Arc::new(Maps::default());
    let (controller, _native) = phone.in_front(&offline, &clock);
    controller.resume().await;
    controller.open_recent_local().await.expect("reopened");
    pinned(&service(&controller), &[id(&first)]).await;
    assert_eq!(offline.count(), 0);
    controller.shut_down().await;
}

#[tokio::test]
async fn saved_coordinates_win_and_are_never_looked_up() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let mut pinned_by_hand = door();
    pinned_by_hand["latitude"] = json!(38.9);
    pinned_by_hand["longitude"] = json!(-9.1);
    let saved = visit(&controller, workspace, "Saved", pinned_by_hand.clone()).await;
    let bare = visit(&controller, workspace, "Bare", Value::Null).await;
    let looked = visit(&controller, workspace, "Looked up", door()).await;
    let shown = service(&controller);
    let answer = pinned(&shown, &[id(&saved)]).await;
    assert!(answer.approximate.is_empty());
    // Without an address there is nothing to look up, and nothing to say.
    assert_eq!(why(&shown, id(&bare)).await, None);
    assert_eq!(maps.count(), 0);
    // Its own door: precise.
    let answer = pinned(&shown, &[id(&looked)]).await;
    assert!(answer.approximate.is_empty());
    keeps(&controller, 1).await;
    // Coordinates typed later take its place, and it is not kept.
    change(
        &controller,
        workspace,
        &looked,
        json!({ADDRESS: pinned_by_hand}),
    )
    .await;
    keeps(&controller, 0).await;
    pinned(&shown, &[id(&looked)]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 38.9);
    assert_eq!(maps.count(), 1);
    controller.shut_down().await;
}

/// A visit with coordinates of its own, and a map that shows it.
async fn placed(controller: &Controller, workspace: Uuid) -> (Value, u64) {
    let mut by_hand = door();
    by_hand["latitude"] = json!(38.9);
    by_hand["longitude"] = json!(-9.1);
    let saved = visit(controller, workspace, "Saved", by_hand).await;
    let map = pinned(&service(controller), &[id(&saved)]).await.map;
    (saved, map)
}

/// The way there is asked of the phone's maps only with a yes to looking
/// saved addresses up, also for a record with coordinates of its own, and
/// what is handed over is one place (ADR 0041 §10, "On the way").
#[tokio::test]
async fn the_way_to_a_record_needs_a_yes_to_address_lookup() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    controller.allow_ways(true).await.expect("kept");
    let (saved, map) = placed(&controller, workspace).await;
    let other = visit(&controller, workspace, "Other", street()).await;
    let shown = service(&controller);

    let to = shown.route(map, id(&saved)).await.expect("allowed");
    assert_eq!((to.map, to.latitude, to.longitude), (map, 38.9, -9.1));
    assert!(!format!("{to:?}").contains("38"), "{to:?}");
    // Only a record on the map the page has open.
    assert_eq!(shown.route(map, id(&other)).await, Err(MapError::NoPin));
    assert_eq!(shown.route(map + 1, id(&saved)).await, Err(MapError::Gone));

    // Neither the default, nor a no, nor a yes to the search is one, and it
    // is read each time.
    for decision in [
        json!({"saved_ios": null}),
        json!({"saved_ios": false}),
        json!({"ios": true, "saved_ios": null}),
    ] {
        decide(&controller, workspace, decision.clone()).await;
        let refused = shown.route(map, id(&saved)).await;
        assert_eq!(refused, Err(MapError::LookupOff), "{decision}");
        let refused = shown.may_route(map, id(&saved)).await;
        assert_eq!(refused, Err(MapError::LookupOff), "{decision}");
    }
    lookup(&controller, workspace, Some(true)).await;
    pinned(&shown, &[id(&saved)]).await;
    assert_eq!(shown.route(map, id(&saved)).await, Err(MapError::Gone));

    let map = pinned(&shown, &[id(&saved)]).await.map;
    shown.page_loaded();
    assert_eq!(shown.route(map, id(&saved)).await, Err(MapError::Gone));
    controller.shut_down().await;
}

/// How far the phone is from many places would say where it is: a showing
/// leads to one record, and all of them together to only so many ways.
#[tokio::test]
async fn a_map_leads_to_one_record_and_the_phone_is_asked_only_so_often() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    controller.allow_ways(true).await.expect("kept");
    let (saved, _) = placed(&controller, workspace).await;
    let other = visit(&controller, workspace, "Other", street()).await;
    let shown = service(&controller);
    let both = [id(&saved), id(&other)];
    let map = pinned(&shown, &both).await.map;

    // Asking whether it may counts for nothing.
    for _ in 0..2 * MAX_ROUTES_WITHIN {
        assert_eq!(shown.may_route(map, id(&other)).await, Ok(()));
    }
    for _ in 0..MAX_ROUTES {
        shown.route(map, id(&saved)).await.expect("allowed");
    }
    let refused = shown.route(map, id(&other)).await;
    assert_eq!(refused, Err(MapError::OtherRoute));
    let refused = shown.route(map, id(&saved)).await;
    assert_eq!(refused, Err(MapError::TooManyRoutes));

    // Another showing begins again, but not without an end, whatever the
    // page does: neither loading it again nor opening the workspace again
    // clears the count.
    let mut asked = MAX_ROUTES as usize;
    while asked < MAX_ROUTES_WITHIN {
        shown.page_loaded();
        let map = pinned(&shown, &both).await.map;
        for _ in 0..MAX_ROUTES.min((MAX_ROUTES_WITHIN - asked) as u32) {
            shown.route(map, id(&other)).await.expect("allowed");
            asked += 1;
        }
    }
    controller.close_local().await;
    controller.open_local(workspace).await.expect("opened");
    let map = pinned(&shown, &both).await.map;
    let refused = shown.route(map, id(&saved)).await;
    assert_eq!(refused, Err(MapError::TooManyRoutes));
    controller.shut_down().await;
}

/// While the records are read again nothing is known of them, so nothing
/// leads to one: the member may no longer see it.
#[tokio::test]
async fn no_way_leads_to_a_record_that_is_being_read_again() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    controller.allow_ways(true).await.expect("kept");
    let (saved, map) = placed(&controller, workspace).await;
    let shown = service(&controller);
    shown.plugins_changed();
    assert_eq!(shown.route(map, id(&saved)).await, Err(MapError::NoPin));
    shown.refresh().await;
    assert!(shown.route(map, id(&saved)).await.is_ok());
    controller.shut_down().await;
}

/// The member's yes to sending where the phone is belongs to them and to
/// one workspace on this phone, and outlives the app until they take it
/// back.
#[tokio::test]
async fn a_way_needs_the_members_own_yes_in_this_workspace() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    assert_eq!(
        controller.allow_ways(true).await,
        Err(MapError::NoWorkspace)
    );
    let workspace = local(&controller).await;
    let (saved, map) = placed(&controller, workspace).await;
    let shown = service(&controller);
    let refused = Err(MapError::WaysNotAllowed);
    assert_eq!(shown.may_route(map, id(&saved)).await, refused);
    assert_eq!(shown.route(map, id(&saved)).await.map(|_| ()), refused);
    controller.allow_ways(true).await.expect("kept");
    assert!(shown.route(map, id(&saved)).await.is_ok());

    // Another workspace on the phone, with another owner, is asked itself.
    controller.close_local().await;
    local(&controller).await;
    assert!(!shown.ways_allowed());
    controller.close_local().await;
    controller.open_local(workspace).await.expect("opened");
    assert!(shown.ways_allowed());
    controller.shut_down().await;

    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.open_local(workspace).await.expect("opened");
    assert!(service(&controller).ways_allowed());
    let map = pinned(&service(&controller), &[id(&saved)]).await.map;
    controller.allow_ways(false).await.expect("kept");
    let answer = service(&controller).route(map, id(&saved)).await;
    assert_eq!(answer.map(|_| ()), refused);
    controller.close_local().await;
    controller.open_local(workspace).await.expect("opened");
    assert!(!service(&controller).ways_allowed());
    controller.shut_down().await;
}

/// Signed in, the yes is kept with the session, and goes with it.
#[tokio::test]
async fn a_signed_in_members_yes_goes_when_they_sign_out() {
    let phone = Phone::new();
    let maps = knowing();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.resume().await;
    assert!(!service(&controller).ways_allowed());
    controller.allow_ways(true).await.expect("kept");
    controller.shut_down().await;

    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.resume().await;
    assert!(service(&controller).ways_allowed());
    controller.sign_out().await;
    assert!(phone.vault.load().await.expect("read").is_none());
    assert_eq!(
        controller.allow_ways(true).await,
        Err(MapError::NoWorkspace)
    );
    local(&controller).await;
    assert!(!service(&controller).ways_allowed());
    controller.shut_down().await;
}

#[tokio::test]
async fn a_poor_match_has_no_pin_and_is_not_asked_for_again_that_day() {
    let phone = Phone::new();
    let maps = Arc::new(Maps::default());
    maps.answer("Guincho", Ok(Some(found("", "", "", "", 39.5))));
    maps.answer("Garrett", Ok(None));
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    let country = visit(&controller, workspace, "Country", street()).await;
    let nowhere = visit(&controller, workspace, "Nowhere", door()).await;
    let shown = service(&controller);
    let ids = [id(&country), id(&nowhere)];
    let first = shown.show(asking("one", &ids)).await.expect("shown");
    let answer = told(&shown, first, |answer| {
        ids.iter()
            .all(|id| answer.missing.get(*id) == Some(&Missing::NotFound))
    })
    .await;
    assert_eq!(answer.unplaced, ids);
    assert_eq!(maps.count(), 2);
    assert_eq!(why(&shown, ids[0]).await, Some(Missing::NotFound));
    assert_eq!(maps.count(), 2);
    // Corrected, it is another address.
    change(
        &controller,
        workspace,
        &nowhere,
        json!({ADDRESS: {"country": "PT"}}),
    )
    .await;
    assert_eq!(why(&shown, ids[1]).await, Some(Missing::NotFound));
    assert_eq!(maps.count(), 2, "too vague to be looked up at all");
    // A day later the maps may know more.
    clock.move_on(chrono::Duration::hours(24));
    maps.answer(
        "Guincho",
        knowing().answers.lock().expect("answers")[0].1.clone(),
    );
    let first = shown.show(asking("two", &ids[..1])).await.expect("shown");
    if first.missing.get(ids[0]) == Some(&Missing::Looking) {
        told(&shown, first, |answer| !answer.placed.is_empty()).await;
    }
    controller.shut_down().await;
}

/// A yes given to what members type in the address box, before saved
/// addresses were ever looked up, is none to sending those; and lookup
/// turned off there is off for these too.
#[tokio::test]
async fn a_yes_to_the_search_is_no_yes_to_saved_addresses() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    decide(
        &controller,
        workspace,
        json!({"ios": true, "saved_ios": null}),
    )
    .await;
    let one = visit(&controller, workspace, "One", street()).await;
    let shown = service(&controller);
    assert_eq!(why(&shown, id(&one)).await, Some(Missing::Undecided));
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 0);
    lookup(&controller, workspace, Some(true)).await;
    pinned(&shown, &[id(&one)]).await;
    keeps(&controller, 1).await;
    decide(&controller, workspace, json!({"ios": false})).await;
    keeps(&controller, 0).await;
    assert_eq!(why(&shown, id(&one)).await, Some(Missing::Off));
    assert_eq!(maps.count(), 1);
    controller.shut_down().await;
}

/// Without a connection, or asked too often, no address would fare better:
/// one is tried and the rest wait with it, and coming back to the app does
/// not begin again.
#[tokio::test]
async fn maps_that_cannot_be_reached_are_asked_once_for_the_whole_queue() {
    let phone = Phone::new();
    let maps = Arc::new(Maps::default());
    maps.answer("PT", Err(NotLookedUp::Unreachable));
    let clock = Clock::now();
    let (controller, native) = phone.in_front(&maps, &clock);
    let positions = controller.local_services().positions();
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    let two = visit(&controller, workspace, "Two", door()).await;
    let shown = service(&controller);
    let ids = [id(&one), id(&two)];
    let all_wait = |answer: &Answer| {
        ids.iter()
            .all(|id| answer.missing.get(*id) == Some(&Missing::Waiting))
    };
    let first = shown.show(asking("one", &ids)).await.expect("shown");
    let mut answer = told(&shown, first, all_wait).await;
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 1);
    for _ in 0..3 {
        native.active(false);
        native.active(true);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 1);

    // The member asks, still offline: one of them, once.
    let mut again = asking("one", &ids);
    again.retry = true;
    positions.set_timing(Timing {
        retry: [Duration::from_millis(1500); 4],
        ..clock.timing()
    });
    let first = shown.show(again).await.expect("shown");
    answer = told(&shown, first, |next| {
        all_wait(next) && next.change > answer.change
    })
    .await;
    assert_eq!(maps.count(), 2);
    // By itself, once there is a connection: all of them.
    let known = knowing();
    *maps.answers.lock().expect("answers") = known.answers.lock().expect("answers").clone();
    told(&shown, answer, |answer| answer.placed.len() == 2).await;
    assert_eq!(maps.count(), 4);
    controller.shut_down().await;
}

/// More addresses than may wait at once: the rest follow, one at a time.
#[tokio::test]
async fn more_than_twenty_addresses_all_have_their_turn() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let mut visits = Vec::new();
    for number in 1..=25 {
        let mut address = door();
        address["line1"] = json!(format!("Rua Garrett {number}"));
        visits.push(visit(&controller, workspace, "Visit", address).await);
    }
    let ids: Vec<&str> = visits.iter().map(id).collect();
    let shown = service(&controller);
    maps.held.store(true, Ordering::SeqCst);
    let first = shown.show(asking("all", &ids)).await.expect("shown");
    // Those beyond the twenty are waited for as the others are.
    assert_eq!(first.missing.len(), 25);
    assert!(first.missing.values().all(|why| *why == Missing::Looking));
    maps.held.store(false, Ordering::SeqCst);
    told(&shown, first, |answer| answer.placed.len() == 25).await;
    assert_eq!(maps.count(), 25);
    assert_eq!(maps.running.lock().expect("running").1, 1);
    controller.shut_down().await;
}

/// Offline: said so, not tried again on every read, and tried again when
/// the member asks or the phone is back online, or by itself after a while.
#[tokio::test]
async fn a_lookup_that_failed_waits_and_is_tried_again_sensibly() {
    let phone = Phone::new();
    let maps = Arc::new(Maps::default());
    let clock = Clock::now();
    let (controller, native) = phone.in_front(&maps, &clock);
    let positions = controller.local_services().positions();
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "Boiler", street()).await;
    let shown = service(&controller);
    let first = shown.show(asking("one", &[id(&one)])).await.expect("shown");
    let waiting = |answer: &Answer| answer.missing.values().any(|why| *why == Missing::Waiting);
    let mut answer = told(&shown, first, waiting).await;
    for _ in 0..3 {
        shown.refresh().await;
        controller.local_change();
    }
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 1);

    // The member asks, still offline: once more.
    let mut again = asking("one", &[id(&one)]);
    again.retry = true;
    let first = shown.show(again.clone()).await.expect("shown");
    assert_eq!(first.missing[id(&one)], Missing::Looking);
    answer = told(&shown, first, |next| {
        waiting(next) && next.change > answer.change
    })
    .await;
    assert_eq!(maps.count(), 2);
    // Away and back is no reason to ask at once.
    native.active(false);
    native.active(true);
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 2);
    // By itself, after a while.
    positions.set_timing(Timing {
        retry: [Duration::from_millis(100); 4],
        ..clock.timing()
    });
    let first = shown.show(again).await.expect("shown");
    assert!(first.change >= answer.change);
    maps.answer(
        "Guincho",
        knowing().answers.lock().expect("answers")[0].1.clone(),
    );
    told(&shown, first, |answer| !answer.placed.is_empty()).await;
    controller.shut_down().await;
}

#[tokio::test]
async fn the_daily_limit_stops_every_lookup_for_a_while() {
    let phone = Phone::new();
    let maps = Arc::new(Maps::default());
    maps.answer("PT", Err(NotLookedUp::DailyLimit));
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    let two = visit(&controller, workspace, "Two", door()).await;
    let shown = service(&controller);
    let ids = [id(&one), id(&two)];
    let first = shown.show(asking("one", &ids)).await.expect("shown");
    told(&shown, first, |answer| {
        ids.iter()
            .all(|id| answer.missing.get(*id) == Some(&Missing::Waiting))
    })
    .await;
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 1);
    controller.shut_down().await;
}

/// Never ahead, never in bulk, never in the background: only what the open
/// map lists, one after the other, and only while the app is in front.
#[tokio::test]
async fn lookups_start_only_for_what_is_shown_in_front_and_one_at_a_time() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let mut visits = Vec::new();
    for number in 1..=3 {
        let mut address = door();
        address["line1"] = json!(format!("Rua Garrett {number}"));
        visits.push(visit(&controller, workspace, "Visit", address).await);
    }
    let later = Utc::now() + chrono::Duration::days(8);
    let far = visit_on(&controller, workspace, "Far", street(), later).await;
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 0, "nothing is shown yet");
    let ids: Vec<&str> = visits.iter().map(id).collect();
    let shown = service(&controller);

    native.active(false);
    assert_eq!(why(&shown, ids[0]).await, Some(Missing::Waiting));
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 0, "not in front");

    // Leaving while they are looked up: the one under way is the last.
    native.active(true);
    maps.held.store(true, Ordering::SeqCst);
    shown.show(asking("all", &ids)).await.expect("shown");
    while maps.count() == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    native.active(false);
    maps.held.store(false, Ordering::SeqCst);
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 1);

    native.active(true);
    let answer = pinned(&shown, &ids).await;
    assert_eq!(answer.approximate.len(), 3, "number 45 is none of them");
    assert_eq!(maps.count(), 3);
    assert_eq!(maps.running.lock().expect("running").1, 1);
    // More than a week ahead is not of the coming days: no position, and
    // nothing to wait for.
    assert_eq!(why(&shown, id(&far)).await, None);
    assert_eq!(maps.count(), 3);
    controller.shut_down().await;
}

/// A finished visit stays on the map of its day, in grey, so where it is
/// stays until that day ends; it is never looked up anew.
#[tokio::test]
async fn a_finished_visit_keeps_its_position_until_its_day_ends() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    let shown = service(&controller);
    let positions = controller.local_services().positions();
    let finish = || json!({"platform.fieldservice:status": "cancelled"});

    let done = visit(&controller, workspace, "Done", street()).await;
    pinned(&shown, &[id(&done)]).await;
    let done = change(&controller, workspace, &done, finish()).await;
    tokio::time::sleep(SETTLED).await;
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 1);
    let answer = pinned(&shown, &[id(&done)]).await;
    assert_eq!(answer.approximate, [id(&done)]);
    assert_eq!(maps.count(), 1);

    // One finished before anyone looked has no position, and is not sent.
    let unseen = visit(&controller, workspace, "Unseen", door()).await;
    change(&controller, workspace, &unseen, finish()).await;
    assert_eq!(why(&shown, id(&unseen)).await, None);
    tokio::time::sleep(SETTLED).await;
    assert_eq!((maps.count(), kept(&controller).await), (1, 1));

    // One of another day is on no map of today: it goes at once.
    let tomorrow = Utc::now() + chrono::Duration::days(1);
    let early = visit_on(&controller, workspace, "Early", door(), tomorrow).await;
    pinned(&shown, &[id(&early)]).await;
    keeps(&controller, 2).await;
    change(&controller, workspace, &early, finish()).await;
    keeps(&controller, 1).await;
    assert_eq!(maps.count(), 2);

    // Its day is over.
    clock.move_on(chrono::Duration::days(1));
    assert_eq!(why(&shown, id(&done)).await, None);
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 0);
    clock.move_on(chrono::Duration::days(-1));

    // Finished or not, it goes at once with a changed address, which is not
    // looked up, with the record, and when lookup is turned off.
    let moved = visit(&controller, workspace, "Moved", street()).await;
    let gone = visit(&controller, workspace, "Gone", street()).await;
    let off = visit(&controller, workspace, "Off", street()).await;
    pinned(&shown, &[id(&moved), id(&gone), id(&off)]).await;
    let asked = maps.count();
    let moved = change(&controller, workspace, &moved, finish()).await;
    let gone = change(&controller, workspace, &gone, finish()).await;
    change(&controller, workspace, &off, finish()).await;
    tokio::time::sleep(SETTLED).await;
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 3);
    change(&controller, workspace, &moved, json!({ADDRESS: door()})).await;
    keeps(&controller, 2).await;
    assert_eq!(why(&shown, id(&moved)).await, None);
    let delete = format!(
        "/api/v1/workspaces/{workspace}/objects/{VISIT}/records/{}?expected_version={}",
        id(&gone),
        gone["version"]
    );
    let (status, refused) = call(&controller, "DELETE", &delete, None).await;
    assert!(status < 300, "{refused}");
    keeps(&controller, 1).await;
    lookup(&controller, workspace, Some(false)).await;
    keeps(&controller, 0).await;
    assert_eq!(why(&shown, id(&off)).await, None);
    assert_eq!(maps.count(), asked);
    controller.shut_down().await;
}

#[tokio::test]
async fn a_position_goes_when_its_visit_is_moved_or_deleted() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let shown = service(&controller);

    // Another address: looked up again, and the old answer goes.
    let moved = visit(&controller, workspace, "Moved", street()).await;
    pinned_and_left(&shown, &[id(&moved)]).await;
    change(&controller, workspace, &moved, json!({ADDRESS: door()})).await;
    keeps(&controller, 0).await;
    pinned(&shown, &[id(&moved)]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 38.71);
    keeps(&controller, 1).await;

    // Put off beyond the coming days.
    let later = Utc::now() + chrono::Duration::days(20);
    change(
        &controller,
        workspace,
        &moved,
        json!({START: later.to_rfc3339()}),
    )
    .await;
    keeps(&controller, 0).await;

    let gone = visit(&controller, workspace, "Gone", street()).await;
    pinned(&shown, &[id(&gone)]).await;
    let path = format!(
        "/api/v1/workspaces/{workspace}/objects/{VISIT}/records/{}",
        id(&gone)
    );
    let version = &gone["version"];
    let delete = format!("{path}?expected_version={version}");
    let (status, refused) = call(&controller, "DELETE", &delete, None).await;
    assert!(status < 300, "{refused}");
    keeps(&controller, 0).await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_position_goes_after_seven_days_and_when_lookup_is_turned_off() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    let shown = service(&controller);
    let positions = controller.local_services().positions();
    // Of six days ahead, so it still is one of the coming days then.
    let starts = Utc::now() + chrono::Duration::days(6);
    let later = visit_on(&controller, workspace, "Later", street(), starts).await;
    pinned_and_left(&shown, &[id(&later)]).await;
    clock.move_on(chrono::Duration::days(5));
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 1);
    // A clock set back says nothing about its age: it goes.
    clock.move_on(chrono::Duration::days(-6));
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 0);
    clock.move_on(chrono::Duration::days(1));
    let going_on = json!({
        "platform.fieldservice:scheduled_end": (starts + chrono::Duration::days(9)).to_rfc3339(),
    });
    change(&controller, workspace, &later, going_on).await;
    pinned_and_left(&shown, &[id(&later)]).await;
    clock.move_on(chrono::Duration::days(7) - chrono::Duration::seconds(60));
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 1);
    clock.move_on(chrono::Duration::seconds(60));
    positions.sweep().await;
    assert_eq!(kept(&controller).await, 0);

    pinned_and_left(&shown, &[id(&later)]).await;
    keeps(&controller, 1).await;
    lookup(&controller, workspace, Some(false)).await;
    keeps(&controller, 0).await;
    assert_eq!(why(&shown, id(&later)).await, Some(Missing::Off));
    assert_eq!(maps.count(), 3);
    controller.shut_down().await;
}

/// Whatever happens while the maps are asked, their answer is kept only
/// for the workspace and the yes it was asked under.
#[tokio::test]
async fn an_answer_that_comes_too_late_is_dropped() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    let shown = service(&controller);
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Meanwhile {
        TurnedOff,
        Closed,
        Reopened,
        AnotherOpened,
    }
    for meanwhile in [
        Meanwhile::TurnedOff,
        Meanwhile::Closed,
        Meanwhile::Reopened,
        Meanwhile::AnotherOpened,
    ] {
        lookup(&controller, workspace, Some(true)).await;
        maps.held.store(true, Ordering::SeqCst);
        let before = maps.count();
        shown
            .show(asking(&Uuid::now_v7().to_string(), &[id(&one)]))
            .await
            .expect("shown");
        while maps.count() == before {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        match meanwhile {
            Meanwhile::TurnedOff => lookup(&controller, workspace, Some(false)).await,
            Meanwhile::Closed => controller.close_local().await,
            Meanwhile::Reopened => {
                controller.close_local().await;
                controller.open_local(workspace).await.expect("reopened");
            }
            Meanwhile::AnotherOpened => {
                controller.close_local().await;
                let other = controller
                    .create_local_with("Other", "Ada", &[PLUGIN.to_owned()])
                    .await
                    .expect("created");
                lookup(&controller, other.id, Some(true)).await;
            }
        }
        maps.held.store(false, Ordering::SeqCst);
        tokio::time::sleep(SETTLED).await;
        if meanwhile == Meanwhile::Closed {
            controller.open_local(workspace).await.expect("reopened");
        }
        assert_eq!(kept(&controller).await, 0, "{meanwhile:?}");
        if meanwhile == Meanwhile::AnotherOpened {
            controller.close_local().await;
            controller.open_local(workspace).await.expect("reopened");
            assert_eq!(kept(&controller).await, 0, "in the first");
        }
    }
    controller.shut_down().await;
}

/// The member closes the workspace: its file stays on the phone, perhaps
/// for good, so nothing looked up stays in it. Quitting the app keeps it.
#[tokio::test]
async fn closing_a_workspace_deletes_its_positions_and_quitting_does_not() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    pinned(&service(&controller), &[id(&one)]).await;
    controller.shut_down().await;

    let (controller, _native) = phone.in_front(&maps, &clock);
    controller.resume().await;
    controller.open_recent_local().await.expect("reopened");
    assert_eq!(kept(&controller).await, 1);
    controller.close_local().await;
    controller.open_local(workspace).await.expect("reopened");
    assert_eq!(kept(&controller).await, 0);
    controller.shut_down().await;

    // Not opened for a week, it is deleted before anything is shown.
    let (controller, _native) = phone.in_front(&maps, &clock);
    controller.resume().await;
    controller.open_recent_local().await.expect("reopened");
    pinned(&service(&controller), &[id(&one)]).await;
    controller.shut_down().await;
    clock.move_on(chrono::Duration::days(7));
    let (controller, _native) = phone.in_front(&maps, &clock);
    controller.resume().await;
    controller.open_recent_local().await.expect("reopened");
    keeps(&controller, 0).await;
    controller.shut_down().await;
}

/// The phone's keys, for a test that opens a local workspace's file itself.
struct PhoneKeys(Arc<MemoryLocalKeys>);

#[async_trait::async_trait]
impl platform_device::DatabaseKeys for PhoneKeys {
    async fn key(
        &self,
        workspace: Uuid,
    ) -> Result<platform_device::DatabaseKey, platform_device::KeyError> {
        use platform_device::app::LocalKeyStore;
        self.0
            .existing(workspace)
            .await?
            .ok_or(platform_device::KeyError::Unavailable)
    }

    async fn destroy(&self, _: Uuid) -> Result<(), platform_device::KeyError> {
        Err(platform_device::KeyError::Unavailable)
    }
}

/// Someone else writes for longer than a close may take: neither what is
/// being deleted nor what the close itself deletes is waited for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_does_not_wait_for_a_write_to_what_is_kept() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    pinned(&service(&controller), &[id(&one)]).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let beside = device_databases(
        phone.directory.path().join("local"),
        Arc::new(PhoneKeys(phone.local_keys.clone())),
    );
    let write = beside.begin(workspace).await.expect("write");
    clock.move_on(chrono::Duration::days(8));
    let sweep = {
        let positions = controller.local_services().positions().clone();
        tokio::spawn(async move { positions.sweep().await })
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    let started = std::time::Instant::now();
    controller.close_local().await;
    let took = started.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    sweep.await.expect("given up");
    drop(write);
    beside.close_all().await;

    // What the close left goes when the file next opens.
    controller.open_local(workspace).await.expect("reopened");
    keeps(&controller, 0).await;
    controller.shut_down().await;
}

/// Someone else, such as a sync, writes for longer than a read waits: what
/// is known is shown once that ends, without anyone asking again, also for
/// another record at the same address.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_known_position_is_shown_after_a_long_write() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    let shown = service(&controller);
    pinned(&shown, &[id(&one)]).await;
    let two = visit(&controller, workspace, "Two", street()).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let beside = device_databases(
        phone.directory.path().join("local"),
        Arc::new(PhoneKeys(phone.local_keys.clone())),
    );
    let write = beside.begin(workspace).await.expect("write");
    let ends = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(7)).await;
        drop(write);
    });
    let ids = [id(&one), id(&two)];
    let answer = shown.show(asking("both", &ids)).await.expect("shown");
    told(&shown, answer, |answer| answer.placed == ids).await;
    ends.await.expect("ended");
    keeps(&controller, 2).await;
    assert_eq!(maps.count(), 1);
    beside.close_all().await;
    controller.shut_down().await;
}

/// An answer that was being written while the rest was gone through is gone
/// through after it, also when nothing was kept before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_just_kept_is_gone_through_too() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    let workspace = local(&controller).await;
    let one = visit(&controller, workspace, "One", street()).await;
    // What the new visit had gone through is over. The next is late enough
    // for the clock to move first.
    tokio::time::sleep(Duration::from_secs(3)).await;
    controller.local_services().positions().set_timing(Timing {
        settle: Duration::from_secs(3),
        ..clock.timing()
    });
    pinned_and_left(&service(&controller), &[id(&one)]).await;
    clock.move_on(chrono::Duration::days(8));
    keeps(&controller, 0).await;
    controller.shut_down().await;
}

fn holds_no_file(phone: &Phone, workspace: Uuid) -> bool {
    let files = device_databases(phone.directory.path(), phone.keys.clone());
    !files.path_for(workspace).exists()
}

async fn decided(replica: &Replica, phone: &Phone, on: bool) {
    let (engine, files) = replica.engine(phone, replica.member());
    let read = engine.workspace_settings().await.expect("settings");
    let change = json!({"address_lookup": {"saved_ios": on}, "expected_version": read.version});
    engine
        .update_workspace_settings(
            serde_json::from_value(change).expect("a change"),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("changed");
    files.close_all().await;
}

/// On a synced phone nobody has decided either, whatever was decided about
/// the search: nothing is sent.
#[tokio::test]
async fn a_synced_phone_sends_nothing_while_undecided() {
    let phone = Phone::new();
    let maps = knowing();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.resume().await;
    let shown = service(&controller);
    assert_eq!(why(&shown, &replica.visit).await, Some(Missing::Undecided));
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(true)))
        .await
        .expect("turned on");
    tokio::time::sleep(SETTLED).await;
    assert_eq!((maps.count(), kept(&controller).await), (0, 0));
    controller.shut_down().await;
}

/// An address the member may not read is not looked up, and one that is
/// hidden from them later is no longer kept.
#[tokio::test]
async fn an_address_hidden_from_the_member_is_neither_sent_nor_kept() {
    let phone = Phone::new();
    let maps = knowing();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    decided(&replica, &phone, true).await;
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.resume().await;
    let shown = service(&controller);
    pinned(&shown, &[&replica.visit]).await;
    keeps(&controller, 1).await;
    hide_address(&replica, &phone).await;
    controller.local_change();
    keeps(&controller, 0).await;
    let page = Uuid::now_v7().to_string();
    if let Ok(answer) = shown.show(asking(&page, &[&replica.visit])).await {
        assert!(answer.placed.is_empty(), "{answer:?}");
    }
    tokio::time::sleep(SETTLED).await;
    assert_eq!((maps.count(), kept(&controller).await), (1, 0));
    controller.shut_down().await;
}

/// Puts the visit's address behind a permission nobody has, as a sync of a
/// changed app would.
async fn hide_address(replica: &Replica, phone: &Phone) {
    hide(replica, phone, "visit", "address").await;
}

async fn hide(replica: &Replica, phone: &Phone, object: &str, name: &str) {
    let mut manifest = field_service();
    let guard = "platform.fieldservice.guarded.read".to_owned();
    manifest.permissions.push(plugin_contract::PermissionDecl {
        id: guard.clone(),
        description: "Read a guarded field".to_owned(),
    });
    manifest
        .objects
        .iter_mut()
        .find(|decl| decl.name == object)
        .and_then(|object| object.fields.iter_mut().find(|field| field.name == name))
        .expect("the field")
        .read_permission = Some(guard);
    let installer = ObjectCaller::plugin_installer(
        replica.session.profile.workspace.id,
        replica.session.profile.member.id,
        PLUGIN,
    );
    let (engine, files) = replica.engine(phone, installer);
    engine
        .install_plugin_objects(&manifest, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("installed");
    files.close_all().await;
}

/// A signed-in member's workspace: the same, and signing out, a wipe and a
/// lease that runs out leave nothing to see.
#[tokio::test]
async fn a_signed_in_member_sees_it_until_the_lease_locks_or_they_sign_out() {
    let phone = Phone::new();
    let maps = knowing();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let workspace = replica.session.profile.workspace.id;
    decided(&replica, &phone, true).await;
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.resume().await;
    let shown = service(&controller);
    let answer = pinned(&shown, &[&replica.visit]).await;
    assert_eq!(answer.approximate, std::slice::from_ref(&replica.visit));
    assert_eq!(kept(&controller).await, 1);

    // An administrator turned it off, and a sync brought that.
    decided(&replica, &phone, false).await;
    controller.local_change();
    keeps(&controller, 0).await;
    decided(&replica, &phone, true).await;
    pinned(&shown, &[&replica.visit]).await;

    let (engine, files) = replica.engine(&phone, replica.member());
    let engine = engine.with_replica();
    let long_ago = Utc::now() - chrono::Duration::hours(2);
    engine.record_contact_at(long_ago).await.expect("contact");
    let page = Uuid::now_v7().to_string();
    let locked = shown.show(asking(&page, &[&replica.visit])).await;
    assert_eq!(locked.expect("open").unread, Some(Unread::Locked));
    assert_eq!(maps.count(), 2);
    files.close_all().await;

    controller.sign_out().await;
    assert_eq!(controller.local_services().positions().kept().await, None);
    assert!(holds_no_file(&phone, workspace));
    controller.shut_down().await;
}

#[tokio::test]
async fn a_wipe_deletes_what_was_looked_up() {
    let wipes = Arc::new(AtomicBool::new(false));
    let asked = wipes.clone();
    let app = axum::Router::new().route(
        "/oauth/token",
        post(move || async move {
            while !asked.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            (
                axum::http::StatusCode::BAD_REQUEST,
                axum::Json(json!({"error": "invalid_grant", "wipe": true})),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    let phone = Phone::new();
    let replica = replica(&phone, format!("http://{address}")).await;
    decided(&replica, &phone, true).await;
    let (controller, _native) = phone.in_front(&knowing(), &Clock::now());
    controller.resume().await;
    pinned(&service(&controller), &[&replica.visit]).await;
    wipes.store(true, Ordering::SeqCst);
    for _ in 0..400 {
        if controller.status().await.phase == Phase::SignedOut {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    assert!(holds_no_file(&phone, replica.session.profile.workspace.id));
    controller.shut_down().await;
}

/// A backup copies the workspace's file, and nothing that was looked up.
#[tokio::test]
async fn a_copy_of_the_file_holds_no_position() {
    let directory = tempfile::tempdir().expect("dir");
    let workspace = Uuid::now_v7();
    let files = device_databases(directory.path(), Arc::new(MemoryKeys::new()));
    let pool = files.pool(workspace).await.expect("open");
    sqlx::query(
        "INSERT INTO device_positions (tenant_id, object, record, path, digest, latitude, \
         longitude, precise, looked_up_at) VALUES (?1, 'o', 'r', 'p', 'd', 39.13, -9.3, 1, 't')",
    )
    .bind(workspace.to_string())
    .execute(&pool)
    .await
    .expect("kept");
    let copy = directory.path().join("copy");
    let key = platform_device::DatabaseKey::generate();
    files
        .export_copy(workspace, &copy, &key, "{}")
        .await
        .expect("copied");
    // Opened by databases that empty nothing as they restore.
    let plain = platform_storage::sqlite::SqliteTenantDatabases::new(
        directory.path().join("restored"),
        &platform_device::positions::store::file_migrations(),
    )
    .with_keys(Arc::new(MemoryKeys::new()));
    let restored = Uuid::now_v7();
    plain
        .import_copy(restored, &copy, &key)
        .await
        .expect("restored");
    let pool = plain.pool(restored).await.expect("open");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM device_positions")
        .fetch_one(&pool)
        .await
        .expect("counted");
    assert_eq!(left, 0);
}

/// The arrival prompt watches a door that was looked up as soon as the
/// answer arrives, and never a point somewhere along a street.
#[tokio::test]
async fn the_arrival_prompt_watches_a_looked_up_door_and_no_street() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let on_street = visit(&controller, workspace, "Street", street()).await;
    visit(&controller, workspace, "Door", door()).await;
    let arrival = controller.local_services().arrival().clone();
    arrival.refresh().await;
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 0, "the prompt is off");
    // Turned on while nobody has decided: nothing is sent for it either.
    lookup(&controller, workspace, None).await;
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(true)))
        .await
        .expect("turned on");
    arrival.refresh().await;
    tokio::time::sleep(SETTLED).await;
    assert_eq!((maps.count(), arrival.status().watched), (0, 0));
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(false)))
        .await
        .expect("turned off");
    lookup(&controller, workspace, Some(true)).await;

    maps.held.store(true, Ordering::SeqCst);
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(true)))
        .await
        .expect("turned on");
    assert_eq!(arrival.status().watched, 0);
    // The map is never opened: the prompt asks by itself.
    maps.held.store(false, Ordering::SeqCst);
    for _ in 0..200 {
        if arrival.status().watched == 1 && maps.count() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(SETTLED).await;
    let watch = arrival.watching().expect("known");
    assert_eq!(watch.circles.len(), 1);
    assert_eq!(watch.circles[0].latitude, 38.71);
    assert_eq!(maps.count(), 2);
    // The map does show the street.
    pinned(&service(&controller), &[id(&on_street)]).await;
    assert_eq!(maps.count(), 2);
    // Turned off, the circle goes as any other does.
    lookup(&controller, workspace, Some(false)).await;
    for _ in 0..200 {
        if arrival.status().watched == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(arrival.status().watched, 0);
    controller.shut_down().await;
}

const SITE: &str = "platform.fieldservice:site_address";
/// What a card's map gives as its address, for a visit's own or its job's.
const OWN_OR_JOBS: &str = "platform.fieldservice:address|platform.fieldservice:job>\
                           platform.fieldservice:site_address";
/// Where a position looked up at the job's address is kept.
const JOBS: &str = "platform.fieldservice:job>platform.fieldservice:site_address";

/// A job at `site` and a visit to it with no address of its own.
async fn visit_to(
    controller: &Controller,
    workspace: Uuid,
    name: &str,
    site: Value,
) -> (Value, Value) {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let job = Some(json!({"name": format!("Job for {name}"), SITE: site}));
    let (status, job) = call(controller, "POST", &format!("{base}/{JOB}/records"), job).await;
    assert_eq!(status, 201, "{job}");
    let visit = json!({
        "name": name,
        "platform.fieldservice:job": job["id"],
        START: Utc::now().to_rfc3339(),
    });
    let path = format!("{base}/{VISIT}/records");
    let (status, visit) = call(controller, "POST", &path, Some(visit)).await;
    assert_eq!(status, 201, "{visit}");
    (job, visit)
}

async fn move_job(controller: &Controller, workspace: Uuid, job: &Value, site: Value) {
    let path = format!(
        "/api/v1/workspaces/{workspace}/objects/{JOB}/records/{}",
        id(job)
    );
    let (_, now) = call(controller, "GET", &path, None).await;
    let body = json!({"expected_version": now["version"], SITE: site});
    let (status, changed) = call(controller, "PATCH", &path, Some(body)).await;
    assert_eq!(status, 200, "{changed}");
}

fn asking_jobs(ids: &[&str]) -> MapRequest {
    MapRequest {
        address: OWN_OR_JOBS.to_owned(),
        ..asking(&Uuid::now_v7().to_string(), ids)
    }
}

async fn pinned_at_jobs(maps: &MapService, ids: &[&str]) {
    let first = maps.show(asking_jobs(ids)).await.expect("shown");
    told(maps, first, |answer| answer.placed.len() == ids.len()).await;
}

async fn leave(maps: &MapService) {
    maps.page_loaded();
    maps.drained().await;
}

async fn kept_under(controller: &Controller) -> Vec<String> {
    let positions = controller.local_services().positions();
    positions.kept_under().await.expect("open")
}

/// A visit without an address is at its job's: that one is looked up, kept
/// as the job's, and gone once the visit is no longer there.
#[tokio::test]
async fn a_visit_without_an_address_is_looked_up_at_its_jobs() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let (job, visit) = visit_to(&controller, workspace, "Boiler", door()).await;
    let card = format!("/api/v1/workspaces/{workspace}/dashboard-cards/{PLUGIN}:todays_visits");
    let (_, card) = call(&controller, "GET", &card, None).await;
    assert_eq!(card["map"]["address"], OWN_OR_JOBS, "{card}");

    let shown = service(&controller);
    pinned_at_jobs(&shown, &[id(&visit)]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 38.71);
    assert_eq!(maps.asked(), ["Rua Garrett 45, 1200-203 Lisboa, PT"]);
    assert_eq!(kept_under(&controller).await, [JOBS]);
    leave(&shown).await;

    // The arrival prompt watches the same place, and asks nothing more.
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(true)))
        .await
        .expect("turned on");
    let arrival = controller.local_services().arrival().clone();
    arrival.refresh().await;
    let watch = arrival.watching().expect("known");
    assert_eq!(watch.circles.len(), 1);
    assert_eq!(watch.circles[0].latitude, 38.71);
    assert_eq!((maps.count(), kept(&controller).await), (1, 1));
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(false)))
        .await
        .expect("turned off");

    // The job moves: the old answer goes and the new address is asked.
    move_job(&controller, workspace, &job, street()).await;
    keeps(&controller, 0).await;
    pinned_at_jobs(&shown, &[id(&visit)]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 39.13);
    assert_eq!((maps.count(), kept(&controller).await), (2, 1));
    leave(&shown).await;

    // The visit gets an address of its own: the job's says nothing of it.
    change(&controller, workspace, &visit, json!({ADDRESS: door()})).await;
    keeps(&controller, 0).await;
    pinned_at_jobs(&shown, &[id(&visit)]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 38.71);
    assert_eq!(kept_under(&controller).await, [ADDRESS]);
    controller.shut_down().await;
}

/// The job's address is read again before it is sent, and before the answer
/// is kept.
#[tokio::test]
async fn a_jobs_address_changed_meanwhile_is_neither_sent_nor_kept() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let (controller, _native) = phone.in_front(&maps, &clock);
    // What is kept is not gone through while this test runs: that would
    // delete what should never have been written.
    controller.local_services().positions().set_timing(Timing {
        settle: Duration::from_secs(3600),
        ..clock.timing()
    });
    let workspace = local(&controller).await;
    let (first_job, first) = visit_to(&controller, workspace, "First", street()).await;
    let (second_job, second) = visit_to(&controller, workspace, "Second", door()).await;
    let shown = service(&controller);
    maps.held.store(true, Ordering::SeqCst);
    shown
        .show(asking_jobs(&[id(&first), id(&second)]))
        .await
        .expect("shown");
    for _ in 0..200 {
        if maps.count() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(maps.count(), 1);
    // The first is being asked about, and the second waits its turn.
    leave(&shown).await;
    move_job(&controller, workspace, &first_job, Value::Null).await;
    move_job(&controller, workspace, &second_job, Value::Null).await;
    maps.held.store(false, Ordering::SeqCst);
    tokio::time::sleep(SETTLED).await;
    assert_eq!(maps.count(), 1, "{:?}", maps.asked());
    assert_eq!(kept(&controller).await, 0);
    controller.shut_down().await;
}

/// Two visits of one job are one lookup, kept for each: when one gets an
/// address of its own, the other keeps the job's.
#[tokio::test]
async fn two_visits_of_one_job_share_its_lookup_and_part() {
    let phone = Phone::new();
    let maps = knowing();
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    let workspace = local(&controller).await;
    let (job, first) = visit_to(&controller, workspace, "First", door()).await;
    let second = json!({
        "name": "Second",
        "platform.fieldservice:job": job["id"],
        START: Utc::now().to_rfc3339(),
    });
    let path = format!("/api/v1/workspaces/{workspace}/objects/{VISIT}/records");
    let (status, second) = call(&controller, "POST", &path, Some(second)).await;
    assert_eq!(status, 201, "{second}");
    let shown = service(&controller);
    pinned_at_jobs(&shown, &[id(&first), id(&second)]).await;
    keeps(&controller, 2).await;
    assert_eq!(kept_under(&controller).await, [JOBS, JOBS]);
    assert_eq!(maps.count(), 1);
    leave(&shown).await;

    change(&controller, workspace, &first, json!({ADDRESS: street()})).await;
    keeps(&controller, 1).await;
    pinned_at_jobs(&shown, &[id(&second)]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 38.71);
    assert_eq!(maps.count(), 1);
    pinned_at_jobs(&shown, &[id(&first), id(&second)]).await;
    let drawing = shown.drawing().expect("drawn");
    let at: Vec<f64> = drawing.pins.iter().map(|pin| pin.latitude).collect();
    assert_eq!(at, [39.13, 38.71]);
    assert_eq!(kept_under(&controller).await, [ADDRESS, JOBS]);
    assert_eq!(maps.count(), 2);
    controller.shut_down().await;
}

/// The synced phone's visit, with no address of its own and its job at
/// `door()`.
async fn at_its_job(replica: &Replica, phone: &Phone) {
    let (engine, files) = replica.engine(phone, replica.member());
    let context = || MutationContext::new(Uuid::now_v7());
    let visit = engine
        .get_record(VISIT, &replica.visit, false)
        .await
        .expect("the visit");
    let job = visit.values["platform.fieldservice:job"]
        .as_str()
        .expect("its job")
        .to_owned();
    let job = engine.get_record(JOB, &job, false).await.expect("the job");
    for (object, record, values) in [
        (VISIT, visit, json!({ADDRESS: null})),
        (JOB, job, json!({SITE: door()})),
    ] {
        engine
            .update_record(
                object,
                &record.public_id,
                record.version,
                &body(values),
                context(),
            )
            .await
            .expect("changed");
    }
    files.close_all().await;
}

/// Neither the job's address, once hidden from the member, nor the job's in
/// place of the visit's own, once that is hidden, is sent or kept.
#[tokio::test]
async fn no_hidden_address_is_sent_for_a_visit_at_its_jobs() {
    for (object, name) in [("job", "site_address"), ("visit", "address")] {
        for before in [false, true] {
            let phone = Phone::new();
            let maps = knowing();
            let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
            decided(&replica, &phone, true).await;
            at_its_job(&replica, &phone).await;
            if before {
                hide(&replica, &phone, object, name).await;
            }
            let (controller, _native) = phone.in_front(&maps, &Clock::now());
            controller.resume().await;
            let shown = service(&controller);
            if !before {
                pinned_at_jobs(&shown, &[&replica.visit]).await;
                assert_eq!(kept_under(&controller).await, [JOBS]);
                hide(&replica, &phone, object, name).await;
                controller.local_change();
                keeps(&controller, 0).await;
            }
            controller
                .change_arrival_settings(|kept| Some(kept.clone().turned(true)))
                .await
                .expect("turned on");
            if let Ok(answer) = shown.show(asking_jobs(&[&replica.visit])).await {
                assert!(answer.placed.is_empty(), "{answer:?}");
            }
            tokio::time::sleep(SETTLED).await;
            assert_eq!(controller.local_services().arrival().status().watched, 0);
            assert_eq!(
                (maps.count(), kept(&controller).await),
                (usize::from(!before), 0),
                "{object} {name} {before}: {:?}",
                maps.asked()
            );
            controller.shut_down().await;
        }
    }
}

/// The route goes to the job's address while the visit has none, and Apple
/// is asked for none once the visit's own is hidden from the member, though
/// the job's is not.
#[tokio::test]
async fn the_way_leads_to_the_jobs_address_and_past_no_hidden_one() {
    let phone = Phone::new();
    let maps = knowing();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    decided(&replica, &phone, true).await;
    at_its_job(&replica, &phone).await;
    let (controller, _native) = phone.in_front(&maps, &Clock::now());
    controller.resume().await;
    controller.allow_ways(true).await.expect("kept");
    let shown = service(&controller);
    let first = shown
        .show(asking_jobs(&[&replica.visit]))
        .await
        .expect("shown");
    let map = told(&shown, first, |answer| answer.placed.len() == 1)
        .await
        .map;
    let to = shown.route(map, &replica.visit).await.expect("allowed");
    assert_eq!((to.latitude, to.longitude), (38.71, -9.3));
    leave(&shown).await;

    hide(&replica, &phone, "visit", "address").await;
    controller.local_change();
    keeps(&controller, 0).await;
    let refused = match shown.show(asking_jobs(&[&replica.visit])).await {
        Ok(answer) => shown.route(answer.map, &replica.visit).await,
        Err(error) => Err(error),
    };
    assert!(refused.is_err(), "{refused:?}");
    tokio::time::sleep(SETTLED).await;
    assert_eq!((maps.count(), kept(&controller).await), (1, 0));
    controller.shut_down().await;
}

/// What an earlier build kept for a visit under another key than the
/// address it is at now is deleted, and never shown.
#[tokio::test]
async fn a_position_kept_under_another_key_is_deleted() {
    let phone = Phone::new();
    let maps = knowing();
    let clock = Clock::now();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    decided(&replica, &phone, true).await;
    at_its_job(&replica, &phone).await;
    let (controller, _native) = phone.in_front(&maps, &clock);
    controller.resume().await;
    pinned_at_jobs(&service(&controller), &[&replica.visit]).await;
    controller.shut_down().await;

    let files = device_databases(phone.directory.path(), phone.keys.clone());
    let workspace = replica.session.profile.workspace.id;
    let pool = files.pool(workspace).await.expect("open");
    for path in [ADDRESS, OWN_OR_JOBS, "platform.fieldservice:job", ">"] {
        sqlx::query(
            "INSERT INTO device_positions (tenant_id, object, record, path, digest, latitude, \
             longitude, precise, looked_up_at) SELECT tenant_id, object, record, ?1, digest, \
             1.0, 1.0, 1, looked_up_at FROM device_positions WHERE path = ?2",
        )
        .bind(path)
        .bind(JOBS)
        .execute(&pool)
        .await
        .expect("kept");
    }
    files.close_all().await;

    let (controller, _native) = phone.in_front(&maps, &clock);
    controller.resume().await;
    keeps(&controller, 1).await;
    assert_eq!(kept_under(&controller).await, [JOBS]);
    let shown = service(&controller);
    pinned_at_jobs(&shown, &[&replica.visit]).await;
    assert_eq!(shown.drawing().expect("drawn").pins[0].latitude, 38.71);
    assert_eq!(maps.count(), 1);
    controller.shut_down().await;
}
