//! Today's records on the phone's own map, through the real controller
//! (ADR 0041 §10): the phone is handed a number, a label and a place for
//! each record the member can open and nothing else, in a workspace that
//! lives only on the phone exactly as in a signed-in one; and nothing is
//! drawn once the workspace is closed, deleted, signed out of or wiped,
//! its lease locks, its plugin is disabled or a record leaves.

use axum::routing::post;
use chrono::Utc;
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LoopbackRedirects, MemoryLocalKeys,
    MemoryLocalWorkspaces, MemoryVault, Phase, ProfileMember, ProfileWorkspace, Services,
    SessionVault, StoredSession,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::maps::{
    AskedPin, Drawing, Frame, MapError, MapHandle, MapRequest, MapService, MapView, PinLook,
};
use platform_device::{device_databases, MemoryKeys};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const ADDRESS: &str = "platform.fieldservice:address";
const START: &str = "platform.fieldservice:scheduled_start";
const SOON: Duration = Duration::from_millis(50);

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

/// The handle the native plugin holds.
fn native(controller: &Controller) -> MapHandle {
    controller
        .grant(&PluginDeclaration::new("maps", &["device.map"]).expect("declared"))
        .map()
        .expect("granted")
}

fn service(controller: &Controller) -> MapService {
    controller.local_services().maps().clone()
}

/// Waits until the phone is handed a drawing that passes `check`.
async fn drawn(handle: &mut MapHandle, check: impl Fn(&Drawing) -> bool) -> Drawing {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(drawing) = handle.changed().await.expect("the app is running") {
                if check(&drawing) {
                    return drawing;
                }
            }
        }
    })
    .await
    .expect("the phone was never handed such a map")
}

/// Waits until the phone is told to draw nothing.
async fn nothing(handle: &mut MapHandle) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while handle
            .changed()
            .await
            .expect("the app is running")
            .is_some()
        {}
    })
    .await
    .expect("the phone was never told to clear its map");
}

fn placed() -> Value {
    json!({"line1": "Rua Garrett 45", "locality": "Lisboa", "country": "PT",
           "latitude": 38.7106, "longitude": -9.1423})
}

fn unplaced() -> Value {
    json!({"line1": "Rua sem ponto", "locality": "Lisboa", "country": "PT"})
}

/// The page's request for the visits `ids`, the first of them next.
fn asking(map: Option<u64>, ids: &[&str]) -> MapRequest {
    MapRequest {
        map,
        object: VISIT.to_owned(),
        address: ADDRESS.to_owned(),
        pins: ids
            .iter()
            .enumerate()
            .map(|(index, id)| AskedPin {
                record: (*id).to_owned(),
                look: if index == 0 {
                    PinLook::Next
                } else {
                    PinLook::Other
                },
                detail: "10:30".to_owned(),
            })
            .collect(),
    }
}

fn id(record: &Value) -> &str {
    record["id"].as_str().expect("id")
}

fn numbers(drawing: &Drawing) -> Vec<u32> {
    drawing.pins.iter().map(|pin| pin.number).collect()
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

fn visits(workspace: Uuid) -> String {
    format!("/api/v1/workspaces/{workspace}/objects/{VISIT}/records")
}

/// A job and a visit at `address`, through the bridge.
async fn visit_at(controller: &Controller, workspace: Uuid, name: &str, address: Value) -> Value {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let (status, job) = call(
        controller,
        "POST",
        &format!("{base}/{JOB}/records"),
        Some(json!({"name": format!("Job for {name}")})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let (status, visit) = call(
        controller,
        "POST",
        &visits(workspace),
        Some(json!({
            "name": name,
            "platform.fieldservice:job": job["id"],
            START: Utc::now().to_rfc3339(),
            ADDRESS: address,
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    visit
}

/// A signed-in member's replica with a visit that has a map position in it, as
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
    let permissions: BTreeSet<String> = [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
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
                ADDRESS: placed(),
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
    };
    phone.vault.save(&session).await.expect("saved");
    Replica {
        session,
        visit: visit.public_id,
    }
}

async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_workspace_on_the_phone_only_draws_the_members_records() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = native(&controller);
    let maps = service(&controller);
    // No workspace: no map, and a page that asks is told so.
    assert!(!maps.is_open());
    assert_eq!(
        maps.show(asking(None, &["vis_1"])).await,
        Err(MapError::NoWorkspace)
    );
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert!(maps.is_open());
    let boiler = visit_at(&controller, local.id, "Boiler at Maria's", placed()).await;
    let quote = visit_at(&controller, local.id, "Quote", unplaced()).await;
    let survey = visit_at(&controller, local.id, "Survey", placed()).await;
    let ids = [id(&boiler), id(&quote), id(&survey), "vis_nothing"];

    // The numbers are those of the page's list, and the visit without a
    // position is said to have none.
    let shown = maps.show(asking(None, &ids)).await.expect("shown");
    assert_eq!(shown.placed, [id(&boiler), id(&survey)]);
    let first = drawn(&mut handle, |_| true).await;
    assert_eq!(first.map, shown.map);
    assert_eq!(numbers(&first), [1, 3]);
    assert_eq!(first.pins[0].label, "1, Boiler at Maria's, 10:30");
    assert_eq!(first.pins[0].look, PinLook::Next);
    assert_eq!(
        (first.pins[0].latitude, first.pins[0].longitude),
        (38.7106, -9.1423)
    );
    // Two at one door stand side by side.
    assert_eq!((first.pins[0].beside, first.pins[1].beside), (0, 1));
    // Nothing the phone does not draw is handed to it: no id, no object,
    // no address.
    let handed = serde_json::to_string(&first).expect("json");
    for private in [
        id(&boiler),
        VISIT,
        "address",
        "Garrett",
        "Lisboa",
        &local.id.to_string(),
    ] {
        assert!(!handed.contains(private), "{private} in {handed}");
    }

    // Where the page leaves room, what covers it and what is selected.
    let view = MapView {
        frame: Frame {
            x: 0.0,
            y: 100.0,
            width: 390.0,
            height: 300.0,
        },
        covered: false,
        selected: Some(3),
    };
    maps.view(shown.map, view.clone()).expect("placed");
    assert_eq!(drawn(&mut handle, |_| true).await.view, view);
    for bad in [f64::NAN, f64::INFINITY, -1.0, 1e9] {
        let mut view = view.clone();
        view.frame.width = bad;
        assert_eq!(maps.view(shown.map, view), Err(MapError::Invalid));
    }

    // A tap is told once, by record; one on a pin that is not there, or of
    // another map, is not.
    handle.tapped(shown.map, 2);
    handle.tapped(shown.map + 1, 1);
    assert_eq!(maps.next(shown.map, shown.change, SOON).await, Ok(None));
    handle.tapped(shown.map, 3);
    let told = maps
        .next(shown.map, shown.change, SOON)
        .await
        .expect("shown")
        .expect("a tap");
    assert_eq!(told.tapped.as_deref(), Some(id(&survey)));
    handle.picture(shown.map, true);
    let told = maps
        .next(shown.map, told.change, SOON)
        .await
        .expect("shown")
        .expect("no picture");
    assert!(told.picture_missing && told.tapped.is_none());
    handle.picture(shown.map, true);
    assert_eq!(maps.next(shown.map, told.change, SOON).await, Ok(None));

    // A visit deleted leaves the map without the page asking.
    let path = format!(
        "{}/{}?expected_version={}",
        visits(local.id),
        id(&survey),
        survey["version"]
    );
    let (status, _) = call(&controller, "DELETE", &path, None).await;
    assert!(status < 300, "{status}");
    let left = drawn(&mut handle, |drawing| drawing.pins.len() == 1).await;
    assert_eq!((left.map, numbers(&left)), (shown.map, vec![1]));
    let told = maps
        .next(shown.map, told.change, Duration::from_secs(20))
        .await
        .expect("shown")
        .expect("one left");
    assert_eq!(told.placed, [id(&boiler)]);

    // Asked again for the same map, it stays that map, and stays where the
    // page left room for it.
    let again = maps
        .show(asking(Some(shown.map), &[id(&quote), id(&boiler)]))
        .await
        .expect("shown");
    assert_eq!(again.map, shown.map);
    let renumbered = drawn(&mut handle, |drawing| numbers(drawing) == [2]).await;
    assert_eq!(renumbered.view, view);
    // None with a position: nothing is drawn, and the page still has it.
    let bare = maps
        .show(asking(Some(shown.map), &[id(&quote)]))
        .await
        .expect("shown");
    assert!(bare.placed.is_empty());
    nothing(&mut handle).await;

    // The plugin disabled: gone at once, and back once it is enabled.
    maps.show(asking(Some(shown.map), &[id(&boiler)]))
        .await
        .expect("shown");
    drawn(&mut handle, |_| true).await;
    controller
        .set_local_plugins(&[(PLUGIN.to_owned(), false)])
        .await
        .expect("disabled");
    assert_eq!(maps.drawing(), None);
    maps.refresh().await;
    assert_eq!(maps.drawing(), None);
    assert_eq!(
        maps.show(asking(None, &[id(&boiler)])).await,
        Err(MapError::NotAvailable)
    );
    controller
        .set_local_plugins(&[(PLUGIN.to_owned(), true)])
        .await
        .expect("enabled");

    // The page leaves, or is loaded again.
    let shown = maps
        .show(asking(None, &[id(&boiler)]))
        .await
        .expect("shown");
    maps.hide(shown.map - 1);
    assert!(maps.is_shown(shown.map));
    maps.hide(shown.map);
    assert_eq!(maps.drawing(), None);
    assert_eq!(
        maps.next(shown.map, 0, SOON).await,
        Err(MapError::Gone),
        "the page is told its map is over"
    );
    maps.show(asking(None, &[id(&boiler)]))
        .await
        .expect("shown");
    maps.page_loaded();
    assert_eq!(maps.drawing(), None);

    // The workspace closed, another opened, then the first deleted.
    let shown = maps
        .show(asking(None, &[id(&boiler)]))
        .await
        .expect("shown");
    let waiting = tokio::spawn({
        let maps = maps.clone();
        async move {
            maps.next(shown.map, shown.change, Duration::from_secs(20))
                .await
        }
    });
    controller.close_local().await;
    assert_eq!(maps.drawing(), None);
    assert_eq!(waiting.await.expect("ran"), Err(MapError::Gone));
    controller
        .create_local_with("Second", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    maps.refresh().await;
    assert_eq!(maps.drawing(), None);
    assert!(maps
        .show(asking(None, &[id(&boiler)]))
        .await
        .expect("asked")
        .placed
        .is_empty());
    controller.close_local().await;
    controller.open_local(local.id).await.expect("reopened");
    maps.show(asking(None, &[id(&boiler)]))
        .await
        .expect("shown");
    assert!(maps.drawing().is_some());
    controller.delete_local(local.id).await.expect("deleted");
    assert_eq!(maps.drawing(), None);
    controller.shut_down().await;
}

#[tokio::test]
async fn sign_out_and_quitting_clear_the_map() {
    for quits in [false, true] {
        let phone = Phone::new();
        let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
        let controller = phone.launch();
        let mut handle = native(&controller);
        controller.resume().await;
        let maps = service(&controller);
        maps.show(asking(None, &[&replica.visit]))
            .await
            .expect("shown");
        assert_eq!(drawn(&mut handle, |_| true).await.pins.len(), 1);
        if !quits {
            controller.sign_out().await;
            assert_eq!(maps.drawing(), None);
        }
        controller.shut_down().await;
        assert_eq!(maps.drawing(), None);
        assert!(!maps.is_open());
    }
}

#[tokio::test]
async fn a_wipe_clears_the_map() {
    // The server answers the wipe only once the map is drawn.
    let shown = Arc::new(AtomicBool::new(false));
    let app = axum::Router::new().route(
        "/oauth/token",
        post({
            let shown = shown.clone();
            move || async move {
                while !shown.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    axum::Json(json!({"error": "invalid_grant", "wipe": true})),
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });

    let phone = Phone::new();
    let replica = replica(&phone, format!("http://{address}")).await;
    let controller = phone.launch();
    let mut handle = native(&controller);
    controller.resume().await;
    let maps = service(&controller);
    maps.show(asking(None, &[&replica.visit]))
        .await
        .expect("shown");
    drawn(&mut handle, |_| true).await;
    shown.store(true, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(20), async {
        while controller.status().await.phase != Phase::SignedOut {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("wiped");
    assert_eq!(maps.drawing(), None);
    nothing(&mut handle).await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_locked_lease_clears_the_map_and_refuses_another() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let engine = engine.with_replica();
    engine.record_contact_at(Utc::now()).await.expect("contact");
    let controller = phone.launch();
    controller.resume().await;
    let maps = service(&controller);
    let shown = maps
        .show(asking(None, &[&replica.visit]))
        .await
        .expect("shown");
    assert!(maps.drawing().is_some());
    engine
        .record_contact_at(Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    maps.refresh().await;
    assert_eq!(maps.drawing(), None);
    let told = maps
        .next(shown.map, shown.change, SOON)
        .await
        .expect("still asked for")
        .expect("changed");
    assert!(told.placed.is_empty());
    assert_eq!(
        maps.show(asking(None, &[&replica.visit])).await,
        Err(MapError::Locked)
    );
    // A sync later it is read again.
    engine.record_contact_at(Utc::now()).await.expect("contact");
    maps.show(asking(None, &[&replica.visit]))
        .await
        .expect("shown");
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

/// Holds whoever calls it while `on`, until it is released.
#[derive(Default)]
struct Held {
    on: AtomicBool,
    waits: AtomicBool,
}

/// A read that began before the workspace closed, before the page left,
/// before another member's workspace opened or before the member's access
/// changed draws nothing, however late it ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_read_draws_nothing_after_a_close() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    for (ends, asks) in [
        ("closed", true),
        ("closed", false),
        ("left", true),
        ("left", false),
        ("another", true),
        ("another", false),
        ("less access", false),
    ] {
        let held = Arc::new(Held::default());
        let maps = MapService::with_read_hook({
            let held = held.clone();
            move || {
                while held.on.load(Ordering::SeqCst) {
                    held.waits.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        });
        maps.opened(engine.clone());
        maps.show(asking(None, &[&replica.visit]))
            .await
            .expect("shown");
        held.on.store(true, Ordering::SeqCst);
        let slow = tokio::spawn({
            let (maps, visit) = (maps.clone(), replica.visit.clone());
            async move {
                if asks {
                    maps.show(asking(None, &[&visit])).await.err()
                } else {
                    maps.refresh().await;
                    None
                }
            }
        });
        until("the slow read has read", || {
            held.waits.load(Ordering::SeqCst)
        })
        .await;
        match ends {
            "closed" => maps.closed(),
            "left" => maps.page_loaded(),
            _ => {
                let member = if ends == "another" {
                    Uuid::now_v7()
                } else {
                    replica.session.profile.member.id
                };
                let nobody = ObjectCaller::new(
                    replica.session.profile.workspace.id,
                    member,
                    BTreeSet::new(),
                    Vec::new(),
                );
                maps.opened(replica.engine(&phone, nobody).0);
            }
        }
        let at_once = maps.drawing();
        held.on.store(false, Ordering::SeqCst);
        let refused = slow.await.expect("slow read");
        let after = maps.drawing();
        maps.closed();
        maps.drained().await;
        assert_eq!((at_once, after), (None, None), "{ends}, asks: {asks}");
        assert_eq!(refused, asks.then_some(MapError::Gone), "{ends}");
    }
    files.close_all().await;
}

/// The member's profile changed while the map is open: what was read as
/// the member they were goes at once, and what they may still see returns.
#[tokio::test]
async fn a_changed_profile_draws_again_only_what_was_read_since() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let maps = MapService::default();
    maps.opened(engine.clone());
    let shown = maps
        .show(asking(None, &[&replica.visit]))
        .await
        .expect("shown");
    maps.opened(engine);
    assert_eq!(maps.drawing(), None);
    maps.refresh().await;
    assert_eq!(maps.drawing().map(|drawing| drawing.map), Some(shown.map));
    // The same member, who may no longer read any visit.
    let less = ObjectCaller::new(
        replica.session.profile.workspace.id,
        replica.session.profile.member.id,
        BTreeSet::new(),
        Vec::new(),
    );
    let (less, more_files) = replica.engine(&phone, less);
    maps.opened(less);
    maps.refresh().await;
    assert_eq!(maps.drawing(), None);
    maps.closed();
    maps.drained().await;
    files.close_all().await;
    more_files.close_all().await;
}
