//! The arrival prompt through the real controller (ADR 0041 §13): what the
//! phone watches follows the member's own setting and today's schedule,
//! in a workspace that lives only on the phone exactly as in a signed-in
//! one, and nothing is watched after the workspace is closed, deleted,
//! signed out of or wiped, after its lease locks, or once the member turns
//! the prompt off.

use axum::routing::post;
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LoopbackRedirects, MemoryLocalKeys,
    MemoryLocalWorkspaces, MemoryVault, Phase, ProfileMember, ProfileWorkspace, Services,
    SessionVault, StoredSession,
};
use platform_device::arrival::{ArrivalHandle, ArrivalSettings, Watch};
use platform_device::capabilities::PluginDeclaration;
use platform_device::{device_databases, MemoryKeys};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";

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

    /// The app launched: a new controller over what the phone kept.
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
fn circles(controller: &Controller) -> ArrivalHandle {
    controller
        .grant(&PluginDeclaration::new("circles", &["device.arrival"]).expect("declared"))
        .arrival()
        .expect("granted")
}

/// The watch list once it has `count` circles.
async fn watching(handle: &mut ArrivalHandle, count: usize) -> Watch {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let watch = handle.changed().await.expect("the app is running");
            if watch.circles.len() == count {
                return watch;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the phone never watched {count} circles"))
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

fn address(latitude: f64) -> Value {
    json!({
        "line1": "Rua das Flores 12", "locality": "Lisboa", "country": "PT",
        "latitude": latitude, "longitude": -9.1427,
    })
}

/// A job and a visit of now at `latitude`, through the bridge.
async fn visit_now(controller: &Controller, workspace: Uuid, name: &str, latitude: f64) -> Value {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let (status, job) = call(
        controller,
        "POST",
        &format!("{base}/{JOB}/records"),
        Some(json!({"name": format!("Job for {name}")})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let now = chrono::Utc::now();
    let (status, visit) = call(
        controller,
        "POST",
        &format!("{base}/{VISIT}/records"),
        Some(json!({
            "name": name,
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:address": address(latitude),
            "platform.fieldservice:scheduled_start": now.to_rfc3339(),
            "platform.fieldservice:scheduled_end": (now + chrono::Duration::hours(1)).to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    visit
}

async fn turn(controller: &Controller, on: bool) {
    controller
        .set_arrival_settings(controller.arrival_settings().turned(on))
        .await
        .expect("saved");
}

#[tokio::test]
async fn a_workspace_on_the_phone_only_is_watched_as_a_signed_in_one_is() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = circles(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert_eq!(controller.status().await.phase, Phase::Local);
    let first = visit_now(&controller, local.id, "Boiler", 38.7101).await;
    visit_now(&controller, local.id, "Radiator", 38.7301).await;

    // Off until the member turns it on: nothing is watched.
    assert!(!controller.arrival_settings().on);
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    let status = controller.local_services().arrival().status();
    assert!(status.offered && !status.enabled, "{status:?}");

    turn(&controller, true).await;
    let watch = watching(&mut handle, 2).await;
    // What the OS is handed: a token, a centre, a radius and a window,
    // and the question in the member's language. No record, no name.
    let handed = format!("{watch:?}");
    for private in ["Boiler", "Radiator", "Rua das Flores", "Job for"] {
        assert!(!handed.contains(private), "{handed}");
    }
    assert!(
        !handed.contains(first["id"].as_str().expect("id")),
        "{handed}"
    );
    assert_eq!(watch.prompts.len(), 1);
    assert_eq!(watch.prompts[0].question, "Are you starting your next job?");
    assert_eq!(
        (
            watch.prompts[0].accept.as_str(),
            watch.prompts[0].decline.as_str()
        ),
        ("Start job", "Not now")
    );
    assert!(watch.circles.iter().all(|circle| circle.radius_m == 150));
    let token = watch
        .circles
        .iter()
        .find(|circle| circle.latitude == 38.7101)
        .expect("the first visit's circle")
        .token
        .clone();

    // The phone entered the circle with the app open: the app asks, and
    // names the record only now, read as the member.
    handle.entered(&token);
    let arrival = controller.local_services().arrival().clone();
    let prompt = arrival
        .next_prompt(Duration::from_secs(5))
        .await
        .expect("a prompt");
    assert!(!prompt.accepted);
    assert_eq!(prompt.question_here, "Are you starting a job here?");
    assert_eq!(prompt.records.len(), 1);
    let record = &prompt.records[0];
    assert_eq!(
        (
            record.object.as_str(),
            record.name.as_str(),
            record.action.as_str()
        ),
        (VISIT, "Boiler", "start")
    );
    // Arriving changed nothing.
    let path = format!(
        "/api/v1/workspaces/{}/objects/{VISIT}/records/{}",
        local.id, record.id
    );
    let (_, unchanged) = call(&controller, "GET", &path, None).await;
    assert_eq!(unchanged["platform.fieldservice:status"], "scheduled");
    assert_eq!(unchanged["version"], first["version"]);

    // The member says yes: the ordinary quick action, through the bridge.
    let (status, started) = call(
        &controller,
        "POST",
        &format!("{path}/quick-actions/start"),
        Some(json!({"expected_version": record.version})),
    )
    .await;
    assert_eq!(status, 200, "{started}");
    assert_eq!(started["platform.fieldservice:status"], "in_progress");
    // A started visit is no longer watched.
    let watch = watching(&mut handle, 1).await;
    assert!(watch.circles.iter().all(|circle| circle.token != token));

    // A prompt still on the lock screen for it does nothing harmful: it
    // names no record, and the action refuses as it does from the card.
    handle.accepted(&token);
    let stale = arrival
        .next_prompt(Duration::from_secs(5))
        .await
        .expect("the stale answer is told");
    assert!(stale.accepted && stale.records.is_empty(), "{stale:?}");
    let (status, refused) = call(
        &controller,
        "POST",
        &format!("{path}/quick-actions/start"),
        Some(json!({"expected_version": started["version"]})),
    )
    .await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "quick_actions.not_offered");
    // A circle the phone never had, or anything that is not a token.
    handle.entered("0123456789abcdef0123456789abcdef");
    handle.entered("../../etc/passwd");
    assert!(arrival
        .next_prompt(Duration::from_millis(600))
        .await
        .is_none());

    // The member's radius, within its limits, is the circle's.
    let mut wider = controller.arrival_settings();
    wider.radius_m = platform_device::arrival::clamp_radius(9_000);
    controller.set_arrival_settings(wider).await.expect("saved");
    let watch = watching(&mut handle, 1).await;
    assert_eq!(watch.circles[0].radius_m, 500);

    // Turned off: nothing is watched, and reports are ignored.
    turn(&controller, false).await;
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    handle.entered(&watch.circles[0].token);
    assert!(arrival
        .next_prompt(Duration::from_millis(600))
        .await
        .is_none());

    // The setting stays with this workspace on this phone, across a
    // close and a launch; another workspace starts with it off.
    turn(&controller, true).await;
    let watch = watching(&mut handle, 1).await;
    controller.close_local().await;
    assert!(
        watching(&mut handle, 0).await.circles.is_empty(),
        "closing the workspace removes its circles"
    );
    let other = controller
        .create_local_with("Second", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert!(!controller.arrival_settings().on);
    visit_now(&controller, other.id, "Elsewhere", 38.75).await;
    controller.close_local().await;
    controller.shut_down().await;

    let controller = phone.launch();
    controller.resume().await;
    let mut handle = circles(&controller);
    controller.open_local(local.id).await.expect("reopened");
    assert!(controller.arrival_settings().on);
    let again = watching(&mut handle, 1).await;
    assert_eq!(
        again.circles[0].token, watch.circles[0].token,
        "a token is the same after a launch"
    );

    // Deleted: its circles go with it.
    controller.delete_local(local.id).await.expect("deleted");
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    controller.shut_down().await;
}

#[tokio::test]
async fn a_launch_that_finds_no_workspace_leaves_the_circles_until_the_app_is_seen() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    // Launched behind a locked phone, the app cannot tell what is open:
    // the list is unknown, and the OS keeps what it holds.
    let arrival = controller.local_services().arrival().clone();
    assert_eq!(arrival.watching(), None);
    arrival.refresh().await;
    assert_eq!(arrival.watching(), None);
    // In front of the member, unlocked, with nothing open: nothing is
    // watched.
    controller.arrival_foreground();
    assert_eq!(arrival.watching(), Some(Watch::default()));
    controller.shut_down().await;
}

/// A signed-in member's replica with a visit of now in it, as a sync would
/// have left it, and the member's session with the prompt on.
async fn replica(phone: &Phone, server: String) -> StoredSession {
    let workspace = Uuid::now_v7();
    let member = Uuid::now_v7();
    let permissions: BTreeSet<String> = [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
        .map(str::to_owned)
        .into();
    let files = device_databases(phone.directory.path(), phone.keys.clone());
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
    let manifest = plugin_contract::Manifest::parse_toml(include_str!(
        "../../../plugins/field-service/plugin.toml"
    ))
    .expect("field service manifest");
    let installer = ObjectService::new(
        store.clone(),
        ObjectCaller::plugin_installer(workspace, member, PLUGIN),
    );
    let context = || MutationContext::new(Uuid::now_v7());
    installer
        .install_plugin_objects(&manifest, context())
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
    let body = |value: Value| value.as_object().cloned().expect("object");
    let job = as_member
        .create_record(JOB, &body(json!({"name": "Boiler job"})), context())
        .await
        .expect("job");
    let now = chrono::Utc::now();
    as_member
        .create_record(
            VISIT,
            &body(json!({
                "name": "Boiler",
                "platform.fieldservice:job": job.public_id,
                "platform.fieldservice:address": address(38.7101),
                "platform.fieldservice:scheduled_start": now.to_rfc3339(),
                "platform.fieldservice:scheduled_end":
                    (now + chrono::Duration::hours(1)).to_rfc3339(),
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
        arrival: ArrivalSettings::default().turned(true),
    };
    phone.vault.save(&session).await.expect("saved");
    session
}

#[tokio::test]
async fn sign_out_removes_every_circle_and_the_next_member_starts_with_it_off() {
    let phone = Phone::new();
    // A server that cannot be reached: the replica opens offline.
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    assert_eq!(watching(&mut handle, 1).await.circles.len(), 1);
    controller.sign_out().await;
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    // The setting went with the session.
    assert!(phone.vault.load().await.expect("vault").is_none());
    assert!(!controller.arrival_settings().on);
    assert!(controller.arrival_settings().key.is_none());
    controller.shut_down().await;
}

#[tokio::test]
async fn a_wipe_removes_every_circle() {
    // A server that refuses the device and asks for its copy to be wiped.
    let app = axum::Router::new().route(
        "/oauth/token",
        post(|| async {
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
    replica(&phone, format!("http://{address}")).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    // The sync loop's first request meets the refusal and wipes.
    controller.resume().await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while controller.bridge().is_some() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("wiped");
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    assert_eq!(
        controller.local_services().arrival().watching(),
        Some(Watch::default())
    );
    assert!(phone.vault.load().await.expect("vault").is_none());
    controller.shut_down().await;
}

#[tokio::test]
async fn a_locked_lease_removes_every_circle_and_a_circle_ends_with_the_lease() {
    let phone = Phone::new();
    let session = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    // The replica's own engine, over the same files, to set its lease.
    let files = device_databases(phone.directory.path(), phone.keys.clone());
    let engine = ObjectService::new(
        Arc::new(SqliteObjectStore::new(files.clone())),
        ObjectCaller::new(
            session.profile.workspace.id,
            session.profile.member.id,
            session.profile.member.permissions.clone(),
            Vec::new(),
        ),
    )
    .with_replica();
    // Half an hour of lease left: the circle ends with it.
    let contact = chrono::Utc::now() - chrono::Duration::minutes(30);
    engine.record_contact_at(contact).await.expect("contact");
    controller.local_services().arrival().refresh().await;
    let watch = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let watch = handle.changed().await.expect("running");
            let ends = (contact + chrono::Duration::hours(1)).timestamp();
            if watch.circles.len() == 1 && watch.circles[0].not_after == ends {
                return watch;
            }
        }
    })
    .await
    .expect("the circle ends with the lease");
    // The lease ran out: the replica locks, and nothing is watched.
    engine
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    controller.local_services().arrival().refresh().await;
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    // Nor does a report for the old circle name anything.
    handle.entered(&watch.circles[0].token);
    assert!(controller
        .local_services()
        .arrival()
        .next_prompt(Duration::from_millis(600))
        .await
        .is_none());
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}
