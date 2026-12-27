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
use platform_device::arrival::{
    ArrivalHandle, ArrivalService, ArrivalSettings, AskedPlaces, Circle, Watch,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::{device_databases, MemoryKeys};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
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

/// A keychain the phone cannot read while it is locked.
#[derive(Default)]
struct LockableVault {
    inner: MemoryVault,
    locked: std::sync::atomic::AtomicBool,
    /// While set, the next save fails.
    refuse: std::sync::atomic::AtomicBool,
    /// While set, a save waits here once it has begun.
    slow: std::sync::atomic::AtomicBool,
    saving: tokio::sync::Notify,
    go_on: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl SessionVault for LockableVault {
    async fn load(&self) -> Result<Option<StoredSession>, platform_device::app::VaultError> {
        if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(platform_device::app::VaultError(
                "the phone is locked".into(),
            ));
        }
        self.inner.load().await
    }

    async fn save(&self, session: &StoredSession) -> Result<(), platform_device::app::VaultError> {
        if self.refuse.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err(platform_device::app::VaultError("no room".into()));
        }
        if self.slow.swap(false, std::sync::atomic::Ordering::SeqCst) {
            self.saving.notify_one();
            self.go_on.notified().await;
        }
        self.inner.save(session).await
    }

    async fn delete(&self) -> Result<(), platform_device::app::VaultError> {
        self.inner.delete().await
    }
}

struct Phone {
    directory: tempfile::TempDir,
    vault: Arc<LockableVault>,
    keys: Arc<MemoryKeys>,
    local_workspaces: Arc<MemoryLocalWorkspaces>,
    local_keys: Arc<MemoryLocalKeys>,
}

impl Phone {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().expect("dir"),
            vault: Arc::new(LockableVault::default()),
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
        .change_arrival_settings(|kept| Some(kept.clone().turned(on)))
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
    controller.local_services().arrival().refresh().await;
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
    controller
        .change_arrival_settings(|kept| {
            Some(ArrivalSettings {
                radius_m: platform_device::arrival::clamp_radius(9_000),
                ..kept.clone()
            })
        })
        .await
        .expect("saved");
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
    controller.arrival_foreground().await;
    assert_eq!(arrival.watching(), Some(Watch::default()));
    controller.shut_down().await;
}

/// A signed-in member's replica with a visit of now in it, as a sync would
/// have left it, and the member's session with the prompt on.
struct Replica {
    session: StoredSession,
    visit: String,
    visit_version: i64,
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

async fn replica(phone: &Phone, server: String) -> Replica {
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
    let visit = as_member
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
        activity: Default::default(),
        reminders: Default::default(),
        ways_from_here: false,
    };
    phone.vault.save(&session).await.expect("saved");
    Replica {
        session,
        visit: visit.public_id,
        visit_version: visit.version,
    }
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
        while controller.status().await.phase != Phase::SignedOut {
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
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    // The replica's own engine, over the same files, to set its lease.
    let (engine, files) = replica.engine(&phone, replica.member());
    let engine = engine.with_replica();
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

#[tokio::test]
async fn quitting_the_app_leaves_what_the_phone_watches() {
    // Signed in.
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    let watched = watching(&mut handle, 1).await;
    controller.shut_down().await;
    // The app is gone, the member is still signed in: the phone still
    // asks, and the next launch finds the same circle.
    assert_eq!(
        controller.local_services().arrival().watching(),
        Some(watched.clone()),
        "quitting must not remove the circles"
    );
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    assert_eq!(
        watching(&mut handle, 1).await.circles[0].token,
        watched.circles[0].token
    );
    controller.sign_out().await;
    controller.shut_down().await;

    // A workspace on the phone only, left open when the app quits.
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = circles(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    visit_now(&controller, local.id, "Boiler", 38.7101).await;
    turn(&controller, true).await;
    let watched = watching(&mut handle, 1).await;
    controller.shut_down().await;
    assert_eq!(
        controller.local_services().arrival().watching(),
        Some(watched),
        "quitting must not remove a local workspace's circles"
    );
}

#[tokio::test]
async fn turning_it_off_removes_every_circle_even_when_the_workspace_cannot_be_read() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = circles(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    visit_now(&controller, local.id, "Boiler", 38.7101).await;
    turn(&controller, true).await;
    watching(&mut handle, 1).await;
    // The phone locked the workspace's file: no read of it succeeds.
    controller.suspend_local().await;
    turn(&controller, false).await;
    assert_eq!(
        controller.local_services().arrival().watching(),
        Some(Watch::default()),
        "off means nothing is watched, whatever can be read"
    );
    controller.resume_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_signed_in_members_circle_goes_when_its_record_is_deleted_or_its_plugin_is_disabled() {
    // The record is deleted.
    let phone = Phone::new();
    let replica_a = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    let watched = watching(&mut handle, 1).await;
    let (engine, files) = replica_a.engine(&phone, replica_a.member());
    engine
        .delete_record(
            VISIT,
            &replica_a.visit,
            replica_a.visit_version,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("deleted");
    controller.local_change();
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    // A question still on the lock screen for it names nothing.
    handle.accepted(&watched.circles[0].token);
    let stale = controller
        .local_services()
        .arrival()
        .next_prompt(Duration::from_secs(5))
        .await
        .expect("the stale answer is told");
    assert!(stale.accepted && stale.records.is_empty(), "{stale:?}");
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;

    // The plugin is disabled in the workspace.
    let phone = Phone::new();
    let replica_b = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    watching(&mut handle, 1).await;
    let (installer, files) = replica_b.engine(
        &phone,
        ObjectCaller::plugin_installer(
            replica_b.session.profile.workspace.id,
            replica_b.session.profile.member.id,
            PLUGIN,
        ),
    );
    installer
        .suspend_plugin_objects(PLUGIN, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("out of service");
    controller.local_change();
    assert!(watching(&mut handle, 0).await.circles.is_empty());
    let status = controller.local_services().arrival().status();
    assert!(!status.offered && status.enabled, "{status:?}");
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn another_workspace_opened_after_a_signed_in_one_starts_with_nothing_watched() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    let before = watching(&mut handle, 1).await;
    controller.sign_out().await;
    assert!(watching(&mut handle, 0).await.circles.is_empty());

    // Another workspace on the same phone: the prompt is off there, and
    // nothing of the first one's is watched or answered.
    let local = controller
        .create_local_with("Second", "Grace", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert!(!controller.arrival_settings().on);
    visit_now(&controller, local.id, "Elsewhere", 38.7101).await;
    let arrival = controller.local_services().arrival().clone();
    arrival.refresh().await;
    assert_eq!(arrival.watching(), Some(Watch::default()));
    handle.entered(&before.circles[0].token);
    assert!(arrival
        .next_prompt(Duration::from_millis(600))
        .await
        .is_none());
    // Turned on here, its circle has a token of its own, at the same place.
    turn(&controller, true).await;
    let after = watching(&mut handle, 1).await;
    assert_ne!(after.circles[0].token, before.circles[0].token);
    handle.entered(&before.circles[0].token);
    assert!(arrival
        .next_prompt(Duration::from_millis(600))
        .await
        .is_none());
    controller.close_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_launch_behind_a_locked_phone_reopens_the_workspace_when_the_app_is_first_seen() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    // The phone is locked: the keychain cannot be read, so nothing opens.
    phone
        .vault
        .locked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    let arrival = controller.local_services().arrival().clone();
    assert_eq!(arrival.watching(), None, "the circles are left alone");
    // The member answered the lock screen's question, which unlocks the
    // phone and brings the app in front.
    let token = "00112233445566778899aabbccddeeff";
    handle.accepted(token);
    phone
        .vault
        .locked
        .store(false, std::sync::atomic::Ordering::SeqCst);
    controller.arrival_foreground().await;
    assert_eq!(controller.status().await.phase, Phase::Ready);
    assert_eq!(watching(&mut handle, 1).await.circles.len(), 1);
    // Their answer waited for the workspace; this token is no circle's.
    let told = arrival
        .next_prompt(Duration::from_secs(5))
        .await
        .expect("the answer is told");
    assert!(told.accepted && told.records.is_empty(), "{told:?}");
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_place_asked_about_is_not_asked_about_again_until_the_member_left_and_came_back() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = circles(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    visit_now(&controller, local.id, "Boiler", 38.7101).await;
    turn(&controller, true).await;
    let token = watching(&mut handle, 1).await.circles[0].token.clone();
    let arrival = controller.local_services().arrival().clone();
    let asked = |arrival: platform_device::arrival::ArrivalService| async move {
        arrival.next_prompt(Duration::from_millis(600)).await
    };

    handle.entered(&token);
    assert!(asked(arrival.clone()).await.is_some(), "asked on arriving");
    // Not now, closing it or ignoring it all mean no. The edge of the
    // circle crossed again, or the same entry reported twice: not asked.
    handle.entered(&token);
    assert!(asked(arrival.clone()).await.is_none(), "asked twice");
    // Left, and back after the visit's start: asked again.
    handle.left(&token);
    handle.entered(&token);
    assert!(
        asked(arrival.clone()).await.is_some(),
        "not asked on return"
    );
    handle.entered(&token);
    assert!(asked(arrival.clone()).await.is_none());
    // A yes on the lock screen is an answer: it is always heard.
    handle.accepted(&token);
    let yes = asked(arrival.clone()).await.expect("the answer");
    assert!(yes.accepted && yes.records.len() == 1, "{yes:?}");
    controller.close_local().await;
    controller.shut_down().await;
}

/// What the phone's native half keeps of the places it asked about. It
/// outlives the app; `None` is nothing kept at all.
type Kept = Arc<Mutex<Option<Vec<u8>>>>;

fn kept_text(kept: &Kept) -> Option<String> {
    kept.lock()
        .expect("kept")
        .clone()
        .map(|bytes| String::from_utf8(bytes).expect("text"))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The phone's native half, standing in for the one on iOS. It owns what
/// was asked about and keeps it itself (`kept`), follows [`AskedPlaces`]
/// as that half does in its own language, and tells the app only what the rule lets
/// through.
struct Native {
    handle: ArrivalHandle,
    kept: Kept,
    places: AskedPlaces,
}

impl Native {
    /// The app launched, perhaps behind a locked phone: what was kept is
    /// read, and only the places whose window is over are forgotten.
    fn launch(controller: &Controller, kept: &Kept) -> Self {
        let places = kept
            .lock()
            .expect("kept")
            .as_deref()
            .map(AskedPlaces::stored)
            .unwrap_or_default();
        let mut native = Self {
            handle: circles(controller),
            kept: kept.clone(),
            places,
        };
        native.places.expire(now());
        native.keep();
        native
    }

    fn keep(&self) {
        *self.kept.lock().expect("kept") =
            (!self.places.is_empty()).then(|| self.places.to_stored());
    }

    /// Takes every list the app hands over, in order, until one has
    /// `count` circles: each makes the memory hold only what it watches.
    async fn handed(&mut self, count: usize) -> Watch {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let watch = self.handle.changed().await.expect("the app is running");
                self.places.watched(&watch.circles);
                self.keep();
                if watch.circles.len() == count {
                    return watch;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the phone was never handed {count} circles"))
    }

    /// Takes whatever lists the app hands over in the next moment.
    async fn drained(&mut self) {
        while let Ok(watch) =
            tokio::time::timeout(Duration::from_millis(500), self.handle.changed()).await
        {
            let watch = watch.expect("the app is running");
            self.places.watched(&watch.circles);
            self.keep();
        }
    }

    /// The OS says the phone entered `circle`. Answers whether the member
    /// is asked; the app hears of the entry only then.
    fn enter(&mut self, circle: &Circle) -> bool {
        let asks = self.places.enters(circle, now());
        self.keep();
        if asks {
            self.handle.entered(&circle.token);
        }
        asks
    }

    /// The OS says the phone left the circle `token`: kept first.
    fn leave(&mut self, token: &str) {
        self.places.leaves(token);
        self.keep();
        self.handle.left(token);
    }
}

async fn prompted(controller: &Controller) -> bool {
    controller
        .local_services()
        .arrival()
        .next_prompt(Duration::from_millis(600))
        .await
        .is_some()
}

#[tokio::test]
async fn what_was_asked_about_survives_a_restart_of_the_app() {
    let phone = Phone::new();
    let kept = Kept::default();
    let controller = phone.launch();
    controller.resume().await;
    let mut native = Native::launch(&controller, &kept);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let visit = visit_now(&controller, local.id, "Boiler", 38.7101).await;
    turn(&controller, true).await;
    let circle = native.handed(1).await.circles[0].clone();
    assert_eq!(kept_text(&kept), None, "nothing asked, nothing kept");

    assert!(native.enter(&circle), "asked on arriving");
    assert!(prompted(&controller).await);
    // What is kept: the circle's token, that the phone has not left, and
    // the end of the circle's window. Nothing else.
    let stored = kept_text(&kept).expect("kept");
    assert_eq!(
        stored,
        format!(
            r#"{{"{}":{{"left":false,"until":{}}}}}"#,
            circle.token, circle.not_after
        )
    );
    let workspace = local.id.to_string();
    for private in [
        "Boiler",
        "Rua das Flores",
        "38.7",
        "9.14",
        visit["id"].as_str().expect("id"),
        workspace.as_str(),
        "Ada",
    ] {
        assert!(!stored.contains(private), "{stored}");
    }

    // The OS ended the app and started it again, on an entry: before the
    // app knows what is open, and after, the place is not asked about.
    controller.shut_down().await;
    let controller = phone.launch();
    controller.resume().await;
    let mut native = Native::launch(&controller, &kept);
    assert_eq!(kept_text(&kept).as_deref(), Some(stored.as_str()));
    assert!(!native.enter(&circle), "asked again after a restart");
    controller.open_local(local.id).await.expect("reopened");
    native.handed(1).await;
    assert_eq!(kept_text(&kept).as_deref(), Some(stored.as_str()));
    assert!(!native.enter(&circle), "asked again once the list is known");
    assert!(!prompted(&controller).await);

    // The phone left while the app was not running: the OS started the
    // app to say so. Started again on the way back, the member is asked.
    controller.shut_down().await;
    let controller = phone.launch();
    controller.resume().await;
    let mut native = Native::launch(&controller, &kept);
    native.leave(&circle.token);
    assert_eq!(
        kept_text(&kept).expect("kept"),
        format!(
            r#"{{"{}":{{"left":true,"until":{}}}}}"#,
            circle.token, circle.not_after
        )
    );
    controller.shut_down().await;
    let controller = phone.launch();
    controller.resume().await;
    let mut native = Native::launch(&controller, &kept);
    assert!(native.enter(&circle), "not asked on return after a restart");
    // The entry waits for the workspace, as an answer does.
    controller.open_local(local.id).await.expect("reopened");
    native.handed(1).await;
    assert!(prompted(&controller).await);
    assert!(!native.enter(&circle), "asked twice");
    controller.close_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn closing_or_deleting_a_workspace_or_turning_it_off_forgets_what_was_asked() {
    let phone = Phone::new();
    let kept = Kept::default();
    let controller = phone.launch();
    controller.resume().await;
    let mut native = Native::launch(&controller, &kept);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    visit_now(&controller, local.id, "Boiler", 38.7101).await;

    // Turned off, even when the workspace cannot be read.
    turn(&controller, true).await;
    let circle = native.handed(1).await.circles[0].clone();
    assert!(native.enter(&circle));
    assert!(kept_text(&kept).is_some());
    controller.suspend_local().await;
    turn(&controller, false).await;
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "turning it off forgets");
    controller.resume_local().await;

    // Turned on again the circle has another token, and starts clean.
    turn(&controller, true).await;
    let again = native.handed(1).await.circles[0].clone();
    assert_ne!(again.token, circle.token);
    assert!(native.enter(&again));
    // Closed by the member.
    controller.close_local().await;
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "closing the workspace forgets");

    // Deleted.
    controller.open_local(local.id).await.expect("reopened");
    let circle = native.handed(1).await.circles[0].clone();
    assert!(native.enter(&circle), "a reopened workspace starts clean");
    controller.delete_local(local.id).await.expect("deleted");
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "deleting the workspace forgets");
    controller.shut_down().await;
}

#[tokio::test]
async fn a_place_no_longer_watched_or_whose_window_is_over_is_forgotten() {
    let phone = Phone::new();
    let kept = Kept::default();
    let controller = phone.launch();
    controller.resume().await;
    let mut native = Native::launch(&controller, &kept);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let first = visit_now(&controller, local.id, "Boiler", 38.7101).await;
    visit_now(&controller, local.id, "Radiator", 38.7301).await;
    turn(&controller, true).await;
    let watch = native.handed(2).await;
    for circle in &watch.circles {
        assert!(native.enter(circle));
    }
    let gone = watch
        .circles
        .iter()
        .find(|circle| circle.latitude == 38.7101)
        .expect("the first visit's circle");
    let stays = watch
        .circles
        .iter()
        .find(|circle| circle.latitude == 38.7301)
        .expect("the second visit's circle");
    // The first visit is started: its circle goes, and its memory with it.
    let (status, started) = call(
        &controller,
        "POST",
        &format!(
            "/api/v1/workspaces/{}/objects/{VISIT}/records/{}/quick-actions/start",
            local.id,
            first["id"].as_str().expect("id")
        ),
        Some(json!({"expected_version": first["version"]})),
    )
    .await;
    assert_eq!(status, 200, "{started}");
    native.handed(1).await;
    let stored = kept_text(&kept).expect("kept");
    assert!(stored.contains(&stays.token), "{stored}");
    assert!(!stored.contains(&gone.token), "{stored}");

    // The app did not run until after the other's window: the next
    // launch, before it knows anything, forgets it.
    controller.shut_down().await;
    let over = format!(
        r#"{{"{}":{{"left":false,"until":{}}}}}"#,
        stays.token,
        now() - 1
    );
    *kept.lock().expect("kept") = Some(over.into_bytes());
    let controller = phone.launch();
    controller.resume().await;
    Native::launch(&controller, &kept);
    assert_eq!(kept_text(&kept), None);
    controller.shut_down().await;
}

/// A signed-in member, asked about their visit's place.
async fn asked_signed_in(phone: &Phone, kept: &Kept) -> (Replica, Arc<Controller>, Native, Circle) {
    let replica = replica(phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut native = Native::launch(&controller, kept);
    controller.resume().await;
    let circle = native.handed(1).await.circles[0].clone();
    assert!(native.enter(&circle));
    assert!(kept_text(kept).is_some());
    (replica, controller, native, circle)
}

#[tokio::test]
async fn signing_out_forgets_what_was_asked_and_the_next_member_starts_clean() {
    let phone = Phone::new();
    let kept = Kept::default();
    let (_, controller, mut native, circle) = asked_signed_in(&phone, &kept).await;
    let left_behind = kept.lock().expect("kept").clone();
    controller.sign_out().await;
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "signing out forgets");
    controller.shut_down().await;

    // Another member signs in on the same phone. Even had the first one's
    // memory stayed (the app ended before the phone was told), their
    // first list removes it: their circles have tokens of their own.
    *kept.lock().expect("kept") = left_behind;
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut native = Native::launch(&controller, &kept);
    controller.resume().await;
    let theirs = native.handed(1).await.circles[0].clone();
    assert_ne!(theirs.token, circle.token);
    assert_eq!(kept_text(&kept), None, "the next member starts clean");
    assert!(native.enter(&theirs), "the next member is asked");
    controller.sign_out().await;
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None);
    controller.shut_down().await;
}

#[tokio::test]
async fn a_wipe_forgets_what_was_asked() {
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
    // Something asked about at an earlier launch, its window still open.
    let kept = Kept::default();
    let before = format!(
        r#"{{"00112233445566778899aabbccddeeff":{{"left":false,"until":{}}}}}"#,
        now() + 3_600
    );
    *kept.lock().expect("kept") = Some(before.clone().into_bytes());
    replica(&phone, format!("http://{address}")).await;
    let controller = phone.launch();
    let mut native = Native::launch(&controller, &kept);
    assert_eq!(kept_text(&kept), Some(before), "a launch forgets nothing");
    // The sync loop's first request meets the refusal and wipes.
    controller.resume().await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while controller.status().await.phase != Phase::SignedOut {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("wiped");
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "a wipe forgets");
    controller.shut_down().await;
}

#[tokio::test]
async fn a_locked_lease_or_a_disabled_plugin_forgets_what_was_asked() {
    // The lease runs out: the replica locks.
    let phone = Phone::new();
    let kept = Kept::default();
    let (replica_a, controller, mut native, _) = asked_signed_in(&phone, &kept).await;
    let (engine, files) = replica_a.engine(&phone, replica_a.member());
    engine
        .with_replica()
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    controller.local_services().arrival().refresh().await;
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "a locked lease forgets");
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;

    // The plugin is disabled in the workspace.
    let phone = Phone::new();
    let kept = Kept::default();
    let (replica_b, controller, mut native, _) = asked_signed_in(&phone, &kept).await;
    let (installer, files) = replica_b.engine(
        &phone,
        ObjectCaller::plugin_installer(
            replica_b.session.profile.workspace.id,
            replica_b.session.profile.member.id,
            PLUGIN,
        ),
    );
    installer
        .suspend_plugin_objects(PLUGIN, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("out of service");
    controller.local_change();
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None, "a disabled plugin forgets");
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_launch_behind_a_locked_phone_or_a_quit_forgets_nothing() {
    let phone = Phone::new();
    let kept = Kept::default();
    let (_, controller, mut native, circle) = asked_signed_in(&phone, &kept).await;
    let stored = kept_text(&kept);
    // Quitting: the member is still signed in, and the native half, which
    // takes every list it is handed, is handed none that forgets.
    controller.shut_down().await;
    native.drained().await;
    assert_eq!(kept_text(&kept), stored, "quitting must forget nothing");

    // The OS starts the app behind a locked phone: nothing can be read,
    // the list is unknown, and what was asked stays as it is.
    phone
        .vault
        .locked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let controller = phone.launch();
    let mut native = Native::launch(&controller, &kept);
    controller.resume().await;
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    controller.local_services().arrival().refresh().await;
    assert_eq!(controller.local_services().arrival().watching(), None);
    native.drained().await;
    assert_eq!(kept_text(&kept), stored);
    assert!(!native.enter(&circle), "asked again behind a locked phone");
    // Unlocked and in front: the workspace reopens, and it still stays.
    phone
        .vault
        .locked
        .store(false, std::sync::atomic::Ordering::SeqCst);
    controller.arrival_foreground().await;
    native.handed(1).await;
    assert_eq!(kept_text(&kept), stored);
    assert!(!native.enter(&circle));
    controller.sign_out().await;
    native.handed(0).await;
    assert_eq!(kept_text(&kept), None);
    controller.shut_down().await;
}

/// A clock that stops the refresh that reads it while `hold` is set,
/// until `release` is called: a read that is slow to finish.
#[derive(Default)]
struct SlowClock {
    hold: std::sync::atomic::AtomicBool,
    held: std::sync::atomic::AtomicBool,
    released: (std::sync::Mutex<bool>, std::sync::Condvar),
}

impl SlowClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        use std::sync::atomic::Ordering;
        if self.hold.swap(false, Ordering::SeqCst) {
            self.held.store(true, Ordering::SeqCst);
            let mut released = self.released.0.lock().expect("lock");
            while !*released {
                released = self.released.1.wait(released).expect("wait");
            }
        }
        chrono::Utc::now()
    }

    fn release(&self) {
        *self.released.0.lock().expect("lock") = true;
        self.released.1.notify_all();
    }
}

async fn until(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The web shell follows the page's language on its own, so a change of
/// language can overlap the member turning the prompt off: it never turns
/// it on again.
#[tokio::test]
async fn a_language_change_during_a_turn_off_does_not_turn_it_on_again() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    watching(&mut handle, 1).await;

    // Turning it off is still being saved when the language changes.
    phone
        .vault
        .slow
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let off = tokio::spawn({
        let controller = controller.clone();
        async move { turn(&controller, false).await }
    });
    phone.vault.saving.notified().await;
    let language = tokio::spawn({
        let controller = controller.clone();
        async move {
            controller
                .change_arrival_settings(|kept| {
                    Some(ArrivalSettings {
                        language: Some("pt-PT".into()),
                        ..kept.clone()
                    })
                })
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    phone.vault.go_on.notify_one();
    off.await.expect("ran");
    language.await.expect("ran").expect("saved");

    let settings = controller.arrival_settings();
    assert!(!settings.on && settings.key.is_none(), "{settings:?}");
    assert_eq!(settings.language.as_deref(), Some("pt-PT"));
    let stored = phone.vault.load().await.expect("vault").expect("session");
    assert!(stored.arrival == settings);
    assert_eq!(
        controller.local_services().arrival().watching(),
        Some(Watch::default())
    );
    controller.shut_down().await;
}

/// A read that began with the prompt on and is slow to finish does not
/// bring the circles back after the member turned it off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_read_begun_before_a_turn_off_never_watches_again() {
    use std::sync::atomic::Ordering;
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let clock = Arc::new(SlowClock::default());
    let reads = clock.clone();
    let service = ArrivalService::new(Arc::new(move || reads.now()));
    let on = ArrivalSettings::default().turned(true);
    service.set_settings(on.clone());
    service.opened(engine);
    until("the place is watched", || {
        service
            .watching()
            .is_some_and(|watch| watch.circles.len() == 1)
    })
    .await;
    clock.hold.store(true, Ordering::SeqCst);
    let slow = tokio::spawn({
        let service = service.clone();
        async move { service.refresh().await }
    });
    until("the slow read has read", || {
        clock.held.load(Ordering::SeqCst)
    })
    .await;
    let mut seen = service.subscribe();
    service.set_settings(on.turned(false));
    let at_once = seen.borrow_and_update().clone();
    let off = tokio::spawn({
        let service = service.clone();
        async move { service.refresh().await }
    });
    tokio::time::sleep(Duration::from_millis(600)).await;
    clock.release();
    slow.await.expect("slow read");
    assert_eq!(
        at_once,
        Some(Watch::default()),
        "off counts at once, not after the slow read"
    );
    assert_eq!(service.watching(), Some(Watch::default()));
    off.await.expect("the read after it was turned off");
    assert_eq!(service.watching(), Some(Watch::default()));
    assert!(
        !seen.has_changed().expect("running"),
        "nothing was handed out after it was off"
    );
    service.closed();
    files.close_all().await;
}

/// A change the phone could not keep changes nothing: what is watched
/// stays, and the next change that is kept does not carry it along.
#[tokio::test]
async fn a_change_that_could_not_be_saved_leaves_the_setting_as_it_was() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = circles(&controller);
    controller.resume().await;
    watching(&mut handle, 1).await;
    let before = controller.arrival_settings();
    phone
        .vault
        .refuse
        .store(true, std::sync::atomic::Ordering::SeqCst);
    controller
        .change_arrival_settings(|kept| Some(kept.clone().turned(false)))
        .await
        .expect_err("not saved");
    assert!(controller.arrival_settings() == before);
    controller
        .change_arrival_settings(|kept| {
            Some(ArrivalSettings {
                language: Some("pt-PT".into()),
                ..kept.clone()
            })
        })
        .await
        .expect("saved");
    let stored = phone.vault.load().await.expect("vault").expect("session");
    assert!(stored.arrival.on && stored.arrival.key == before.key);
    // A change its maker no longer wants is not made either.
    controller
        .change_arrival_settings(|_| None)
        .await
        .expect_err("not wanted");
    assert!(controller.arrival_settings() == stored.arrival);
    controller.shut_down().await;
}

/// Signing in again is another session, even as the same member in the same
/// workspace; a new engine for the member who stays signed in is not.
#[tokio::test]
async fn the_same_member_signed_in_again_is_another_session() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let service = ArrivalService::new(Arc::new(chrono::Utc::now));
    service.opened(engine.clone());
    let first = service.whose();
    assert!(first.is_some());
    service.opened(engine.clone());
    assert_eq!(service.whose(), first, "a profile read again");
    service.closed();
    assert_eq!(service.whose(), None);
    service.opened(engine);
    assert_ne!(service.whose(), first);
    service.closed();
    service.drained().await;
    files.close_all().await;
}
