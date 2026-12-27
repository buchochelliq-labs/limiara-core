//! The activity in progress through the real controller (ADR 0054 §2-§4):
//! what the phone's lock screen shows follows the member's own setting and
//! their own records in progress, in a workspace that lives only on the
//! phone exactly as in a signed-in one. The phone is handed a label, a
//! start time and a token and nothing else, and nothing is shown after
//! the record is done, the workspace is closed, deleted, signed out of or
//! wiped, after its lease locks, or once the member turns it off.

use axum::routing::post;
use platform_device::activity::{
    ActivityHandle, ActivityService, ActivitySettings, ActivitySettingsError, Arriving,
    Destination, Showing, Way, MAX_TRAVEL,
};
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LoopbackRedirects, MemoryLocalKeys,
    MemoryLocalWorkspaces, MemoryVault, Phase, ProfileMember, ProfileWorkspace, Services,
    SessionVault, StoredSession,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::{device_databases, MemoryKeys};
use platform_objects::record_places::AddressPath;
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
const ACTIVITY: &str = "platform.fieldservice:visit_in_progress";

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
fn lock_screen(controller: &Controller) -> ActivityHandle {
    controller
        .grant(&PluginDeclaration::new("notices", &["device.activity"]).expect("declared"))
        .activity()
        .expect("granted")
}

/// What the phone is handed once it is an activity.
async fn shown(handle: &mut ActivityHandle) -> Showing {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(showing) = handle.changed().await.expect("the app is running") {
                return showing;
            }
        }
    })
    .await
    .expect("the phone was never handed an activity")
}

/// Waits until the phone is handed "nothing".
async fn nothing(handle: &mut ActivityHandle) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while handle
            .changed()
            .await
            .expect("the app is running")
            .is_some()
        {}
    })
    .await
    .expect("the phone was never told to show nothing");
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

/// A job and a scheduled visit of now, through the bridge.
async fn visit_now(controller: &Controller, workspace: Uuid, name: &str, extra: Value) -> Value {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let (status, job) = call(
        controller,
        "POST",
        &format!("{base}/{JOB}/records"),
        Some(json!({"name": format!("Job for {name}")})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let mut body = json!({
        "name": name,
        "platform.fieldservice:job": job["id"],
        "platform.fieldservice:address": {
            "line1": "Rua das Flores 12", "locality": "Lisboa", "country": "PT",
        },
        "platform.fieldservice:scheduled_start": chrono::Utc::now().to_rfc3339(),
    });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        body.extend(extra.clone());
    }
    let (status, visit) = call(
        controller,
        "POST",
        &format!("{base}/{VISIT}/records"),
        Some(body),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    visit
}

/// The visit's ordinary quick action, as the member taps it in the app.
async fn tap(controller: &Controller, workspace: Uuid, visit: &Value, action: &str) -> Value {
    let id = visit["id"].as_str().expect("id");
    let path = format!("{}/{id}", visits(workspace));
    let (_, current) = call(controller, "GET", &path, None).await;
    let values = if action == "done" {
        json!({"platform.fieldservice:completion_notes": "Replaced the valve"})
    } else {
        json!({})
    };
    let (status, after) = call(
        controller,
        "POST",
        &format!("{path}/quick-actions/{action}"),
        Some(json!({"expected_version": current["version"], "values": values})),
    )
    .await;
    assert_eq!(status, 200, "{action}: {after}");
    after
}

async fn turn(controller: &Controller, on: bool) {
    controller
        .set_activity(Some((ACTIVITY, on)), None)
        .await
        .expect("saved");
}

fn seconds(value: &Value) -> i64 {
    chrono::DateTime::parse_from_rfc3339(value.as_str().expect("a time"))
        .expect("rfc 3339")
        .timestamp()
}

#[tokio::test]
async fn a_workspace_on_the_phone_only_shows_the_visit_in_progress_from_start_to_done() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert_eq!(controller.status().await.phase, Phase::Local);
    let boiler = visit_now(&controller, local.id, "Boiler at Maria's", json!({})).await;
    let radiator = visit_now(&controller, local.id, "Radiator", json!({})).await;
    let activity = controller.local_services().activity().clone();

    // Off until the member turns it on: nothing is shown, even with a
    // visit in progress.
    assert!(controller.activity_settings().on.is_empty());
    let started = tap(&controller, local.id, &boiler, "start").await;
    assert_eq!(started["platform.fieldservice:status"], "in_progress");
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(None));
    let status = activity.status(None);
    assert_eq!(status.activities.len(), 1, "{status:?}");
    assert!(!status.activities[0].enabled && !status.showing);
    assert_eq!(
        status.activities[0].setting,
        "Show on the lock screen the visit you are on the way to or working on"
    );
    assert_eq!(
        (
            status.activities[0].object.as_str(),
            status.activities[0].when_field.as_str(),
            status.activities[0].since_field.as_str()
        ),
        (
            VISIT,
            "platform.fieldservice:status",
            "platform.fieldservice:started_at"
        )
    );
    // Only what the workspace declares can be turned on.
    assert_eq!(
        controller
            .set_activity(Some(("platform.fieldservice:nothing", true)), None)
            .await,
        Err(ActivitySettingsError::NotOffered)
    );

    // Turned on: the visit already in progress is shown.
    turn(&controller, true).await;
    let first = shown(&mut handle).await;
    // Exactly what the OS is handed: the plugin's label, the time the
    // visit started, and a token.
    assert_eq!(
        first,
        Showing {
            label: "Visit in progress".into(),
            since: seconds(&started["platform.fieldservice:started_at"]),
            arrival: None,
            // A workspace on the phone only has no lease: never stale.
            stale_at: None,
            token: first.token.clone(),
        }
    );
    assert_eq!(first.token.len(), 32);
    assert!(first.token.chars().all(|c| c.is_ascii_hexdigit()));
    let handed = format!("{first:?}");
    for private in [
        "Boiler",
        "Maria",
        "Rua das Flores",
        "Job for",
        "in_progress",
        boiler["id"].as_str().expect("id"),
        &local.id.to_string(),
    ] {
        assert!(!handed.contains(private), "{handed}");
    }
    assert!(activity.status(None).showing);

    // A second visit started later: still one activity, for the earliest.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let second = tap(&controller, local.id, &radiator, "start").await;
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(Some(first.clone())));

    // Done on the first: the same activity moves on to the next.
    tap(&controller, local.id, &boiler, "done").await;
    let next = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let showing = shown(&mut handle).await;
            if showing.token != first.token {
                return showing;
            }
        }
    })
    .await
    .expect("the next visit is shown");
    assert_eq!(next.label, "Visit in progress");
    assert_eq!(
        next.since,
        seconds(&second["platform.fieldservice:started_at"])
    );

    // The label is the plugin's, in the member's language. A workspace
    // cannot put its own words there.
    controller
        .set_activity(None, Some("pt".into()))
        .await
        .expect("language");
    let portuguese = shown(&mut handle).await;
    assert_eq!(portuguese.label, "Visita em curso");
    assert_eq!(portuguese.token, next.token);
    let object = format!("/api/v1/workspaces/{}/objects/{VISIT}", local.id);
    let (_, definition) = call(&controller, "GET", &object, None).await;
    let (status, renamed) = call(
        &controller,
        "PATCH",
        &object,
        Some(json!({
            "expected_version": definition["version"],
            "label": "Maria Silva",
            "plural_label": "Maria Silvas",
        })),
    )
    .await;
    // The plugin's words are the plugin's: the workspace is refused, and
    // nothing it stores is read for the label either way.
    assert_eq!(status, 409, "{renamed}");
    assert_eq!(renamed["code"], "objects.plugin_owned", "{renamed}");
    controller
        .set_activity(None, Some("en".into()))
        .await
        .expect("language");
    let english = shown(&mut handle).await;
    assert_eq!(english.label, "Visit in progress");

    // Done on the last: nothing is shown.
    tap(&controller, local.id, &radiator, "done").await;
    nothing(&mut handle).await;
    assert!(!activity.status(None).showing);

    // Start, with the app in front: shown at once.
    let third = visit_now(&controller, local.id, "Tap", json!({})).await;
    let started = tap(&controller, local.id, &third, "start").await;
    let again = shown(&mut handle).await;
    assert_eq!(
        again.since,
        seconds(&started["platform.fieldservice:started_at"])
    );
    assert_ne!(again.token, next.token, "another record, another token");

    // Tapping it opens the list of its object: told to the page only.
    handle.tapped();
    assert_eq!(
        activity.next_open(Duration::from_secs(5)).await.as_deref(),
        Some(VISIT)
    );
    assert_eq!(activity.next_open(Duration::from_millis(300)).await, None);

    // A page that was reloaded leaves its request behind: the next page's
    // takes over, and the tap is told to that page only.
    let ask = || {
        let activity = activity.clone();
        tokio::spawn(async move { activity.next_open(Duration::from_secs(20)).await })
    };
    let abandoned = ask();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let current = ask();
    let replaced = tokio::time::timeout(Duration::from_secs(5), abandoned).await;
    assert!(matches!(replaced, Ok(Ok(None))), "{replaced:?}");
    handle.tapped();
    assert_eq!(current.await.expect("ran").as_deref(), Some(VISIT));

    // Turned off: nothing is shown.
    turn(&controller, false).await;
    nothing(&mut handle).await;

    // The setting stays with this workspace on this phone, across a close
    // and a launch; another workspace starts with it off.
    turn(&controller, true).await;
    shown(&mut handle).await;
    controller.close_local().await;
    nothing(&mut handle).await;
    let other = controller
        .create_local_with("Second", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert!(controller.activity_settings().on.is_empty());
    let elsewhere = visit_now(&controller, other.id, "Elsewhere", json!({})).await;
    tap(&controller, other.id, &elsewhere, "start").await;
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(None));
    controller.close_local().await;
    controller.shut_down().await;

    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    controller.open_local(local.id).await.expect("reopened");
    assert_eq!(controller.activity_settings().on, [ACTIVITY]);
    let reopened = shown(&mut handle).await;
    assert_eq!(
        (reopened.label.as_str(), reopened.since),
        ("Visit in progress", again.since)
    );

    // The plugin disabled: nothing is shown.
    controller
        .set_local_plugins(&[(PLUGIN.to_owned(), false)])
        .await
        .expect("disabled");
    nothing(&mut handle).await;
    controller
        .set_local_plugins(&[(PLUGIN.to_owned(), true)])
        .await
        .expect("enabled");
    shown(&mut handle).await;

    // Deleted: what it showed goes with it.
    controller.delete_local(local.id).await.expect("deleted");
    nothing(&mut handle).await;
    controller.shut_down().await;
}

const ARRIVE: &str = "Arrive about {time}";

fn way(visit: &Value) -> Way {
    Way {
        object: VISIT.into(),
        record: visit["id"].as_str().expect("id").into(),
        address: "platform.fieldservice:address".into(),
    }
}

/// The address of `visit` as it is there, for what a map read of it.
fn address_of(visit: &Value) -> Destination {
    let field = "platform.fieldservice:address";
    Destination(AddressPath::own(field), visit[field].clone())
}

/// The member asked for the route to `visit`, which takes `seconds`.
async fn asked(activity: &ActivityService, visit: &Value, seconds: u32) -> Option<i64> {
    let held = activity.arrives(way(visit), address_of(visit), seconds, || true);
    held.await.map(|arrival| arrival.arrives_at)
}

async fn route_to(activity: &ActivityService, visit: &Value, seconds: u32) -> i64 {
    asked(activity, visit, seconds).await.expect("held")
}

/// About when the member arrives is one time, held in one place, for as long
/// as it is true.
#[tokio::test]
async fn about_when_the_member_arrives_is_shown_until_it_is_not_true() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let _handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let activity = controller.local_services().activity().clone();
    let shows = || activity.showing().flatten().expect("shown");
    let boiler = visit_now(&controller, local.id, "Boiler", json!({})).await;
    let id = boiler["id"].as_str().expect("id");
    tap(&controller, local.id, &boiler, "on_my_way").await;

    // Known to the card with the lock screen off, and to both once it is on.
    let first = route_to(&activity, &boiler, 900).await;
    assert_eq!(activity.showing(), Some(None));
    assert_eq!(
        activity.arrival(id).await.map(|a| a.arrives_at),
        Some(first)
    );
    turn(&controller, true).await;
    activity.refresh().await;
    let shown = shows();
    let arriving = |at| Arriving {
        text: ARRIVE.into(),
        at,
    };
    assert_eq!(shown.arrival, Some(arriving(first)));
    assert_eq!(shown.stale_at, Some(first), "iOS takes it away by itself");
    assert_eq!(shown.label, "On the way");
    let status = activity.status(None);
    assert!(status.activities[0].earlier.as_ref().expect("way").arrival);

    // The route asked for again: the same activity, another time.
    let second = route_to(&activity, &boiler, 1_800).await;
    assert_eq!(shows().arrival, Some(arriving(second)));
    assert_eq!(shows().token, shown.token);
    controller
        .set_activity(None, Some("pt".into()))
        .await
        .expect("language");
    activity.refresh().await;
    let words = shows().arrival.expect("still known").text;
    assert_eq!(words, "Chegada cerca das {time}");

    // It passes: nothing claims it, and the way goes on.
    // Whether it is still held when the call answers is not asked: on a slow
    // phone the second can be over by then.
    asked(&activity, &boiler, 1).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while shows().arrival.is_some() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("taken away with nothing else happening");
    assert_eq!((shows().since, shows().stale_at), (shown.since, None));
    assert_eq!(activity.arrival(id).await, None);

    // Another address: the route led somewhere else.
    route_to(&activity, &boiler, 900).await;
    let path = format!("{}/{id}", visits(local.id));
    let (_, current) = call(&controller, "GET", &path, None).await;
    let address = json!({"line1": "Rua Garrett 45", "locality": "Lisboa", "country": "PT"});
    let moved = json!({"expected_version": current["version"],
        "platform.fieldservice:address": address});
    let (status, moved) = call(&controller, "PATCH", &path, Some(moved)).await;
    assert_eq!(status, 200, "{moved}");
    assert_eq!(activity.arrival(id).await, None);
    assert_eq!(shows().arrival, None);

    // Nor is one held that was worked out for the address of before.
    assert_eq!(asked(&activity, &boiler, 900).await, None);
    assert_eq!(shows().arrival, None);
    let boiler = moved;

    // The yes taken back, before or after it is held.
    route_to(&activity, &boiler, 900).await;
    activity.forget_arrivals().await;
    assert_eq!(shows().arrival, None);

    let late = activity.arrives(way(&boiler), address_of(&boiler), 900, || false);
    assert_eq!(late.await, None);
    assert_eq!(activity.arrival(id).await, None);

    // Longer than a time of the clock can say: neither held nor shown, and
    // what was known before is not either.
    assert_eq!(MAX_TRAVEL, 12 * 60 * 60);
    route_to(&activity, &boiler, MAX_TRAVEL).await;
    assert!(shows().arrival.is_some());
    assert_eq!(asked(&activity, &boiler, MAX_TRAVEL + 60).await, None);
    assert_eq!(activity.arrival(id).await, None);
    assert_eq!(shows().arrival, None);

    // Not going, then off again: the time was of the way before.
    route_to(&activity, &boiler, 900).await;
    move_to(&controller, local.id, &boiler, "scheduled").await;
    assert_eq!(activity.arrival(id).await, None);
    tap(&controller, local.id, &boiler, "on_my_way").await;
    activity.refresh().await;
    assert_eq!(shows().arrival, None);

    // Start: the work, with no arrival, and none left behind.
    route_to(&activity, &boiler, 900).await;
    tap(&controller, local.id, &boiler, "start").await;
    activity.refresh().await;
    assert_eq!(
        (shows().label.as_str(), shows().arrival),
        ("Visita em curso", None)
    );
    assert_eq!(activity.arrival(id).await, None);
    controller.shut_down().await;
}

/// An answer can come long after the member asked: what they did meanwhile
/// decides, and it never becomes the time of a later way.
#[tokio::test]
async fn an_answer_that_comes_late_is_not_the_time_of_another_way() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let _handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    turn(&controller, true).await;
    let activity = controller.local_services().activity().clone();
    let shows = || activity.showing().flatten();
    let boiler = visit_now(&controller, local.id, "Boiler", json!({})).await;
    let id = boiler["id"].as_str().expect("id");

    // After Not going: held for the card only, and gone at the next On my way.
    tap(&controller, local.id, &boiler, "on_my_way").await;
    move_to(&controller, local.id, &boiler, "scheduled").await;
    asked(&activity, &boiler, 900).await;
    assert_eq!(shows(), None);
    tap(&controller, local.id, &boiler, "on_my_way").await;
    activity.refresh().await;
    assert_eq!(shows().expect("on the way").arrival, None);
    assert_eq!(activity.arrival(id).await, None);

    // A route to one visit while another is shown: its card has the time,
    // and the lock screen says nothing of it.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let radiator = visit_now(&controller, local.id, "Radiator", json!({})).await;
    tap(&controller, local.id, &radiator, "on_my_way").await;
    let first = route_to(&activity, &boiler, 900).await;
    assert_eq!(shows().expect("the radiator").arrival, None);
    let second = route_to(&activity, &radiator, 1_800).await;
    let arriving = |shown: Option<Showing>| shown.and_then(|s| s.arrival).map(|a| a.at);
    assert_eq!(arriving(shows()), Some(second));
    move_to(&controller, local.id, &radiator, "scheduled").await;
    activity.refresh().await;
    assert_eq!(arriving(shows()), Some(first), "the boiler's own");

    // After Start, after Done, and after the workspace closed.
    tap(&controller, local.id, &boiler, "start").await;
    assert_eq!(asked(&activity, &boiler, 900).await, None);
    assert_eq!(arriving(shows()), None);
    tap(&controller, local.id, &boiler, "done").await;
    asked(&activity, &boiler, 900).await;
    assert_eq!(shows(), None);
    controller.close_local().await;
    assert_eq!(asked(&activity, &boiler, 900).await, None);
    assert_eq!(activity.arrival(id).await, None);
    controller.shut_down().await;
}

/// iOS is given one moment to draw anew: with the lease running out within
/// an activity's life, that moment is the lease's and no arrival is shown.
/// Once it has run out, none is held.
#[tokio::test]
async fn a_lease_keeps_its_place_before_an_arrival_and_takes_it_when_it_runs_out() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
    let activity = controller.local_services().activity().clone();
    // The hour's lease has just begun.
    let (engine, files) = replica.engine(&phone, replica.member());
    let engine = engine.with_replica();
    let contact = |hours| {
        let at = chrono::Utc::now() - chrono::Duration::hours(hours);
        engine.record_contact_at(at)
    };
    contact(0).await.expect("contact");
    let path = format!(
        "{}/{}",
        visits(replica.session.profile.workspace.id),
        replica.visit
    );
    let (_, current) = call(&controller, "GET", &path, None).await;
    let change = json!({
        "expected_version": current["version"],
        "platform.fieldservice:status": "on_the_way",
        "platform.fieldservice:set_off_at": chrono::Utc::now().to_rfc3339(),
        "platform.fieldservice:address": {"line1": "Rua Garrett 45", "country": "PT"},
    });
    let (status, changed) = call(&controller, "PATCH", &path, Some(change)).await;
    assert_eq!(status, 200, "{changed}");
    let at = route_to(&activity, &changed, 900).await;
    assert_eq!(
        activity.arrival(&replica.visit).await.map(|a| a.arrives_at),
        Some(at),
        "the card still has it"
    );
    let shown = activity.showing().flatten().expect("shown");
    assert_eq!((shown.label.as_str(), shown.arrival), ("On the way", None));
    assert!(shown.stale_at.expect("the lease") > at);
    // Once the lease has run out, the locked workspace answers no arrival,
    // holds no new one, and has none left when it opens again.
    contact(2).await.expect("contact two hours ago");
    assert_eq!(activity.arrival(&replica.visit).await, None, "locked");
    assert_eq!(asked(&activity, &changed, 900).await, None, "locked");
    contact(0).await.expect("contact again");
    assert_eq!(activity.arrival(&replica.visit).await, None, "forgotten");
    route_to(&activity, &changed, 900).await;
    files.close_all().await;
    controller.sign_out().await;
    assert_eq!(activity.arrival(&replica.visit).await, None);
    controller.shut_down().await;
}

/// An ordinary edit of the visit's status, as from its path.
async fn move_to(controller: &Controller, workspace: Uuid, visit: &Value, status: &str) -> Value {
    let path = format!(
        "{}/{}",
        visits(workspace),
        visit["id"].as_str().expect("id")
    );
    let (_, current) = call(controller, "GET", &path, None).await;
    let (answer, after) = call(
        controller,
        "PATCH",
        &path,
        Some(json!({
            "expected_version": current["version"],
            "platform.fieldservice:status": status,
        })),
    )
    .await;
    assert_eq!(answer, 200, "{after}");
    after
}

/// The next thing the phone is handed that is not `last`.
async fn after(handle: &mut ActivityHandle, last: &Showing) -> Option<Showing> {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let next = handle.changed().await.expect("the app is running");
            if next.as_ref() != Some(last) {
                return next;
            }
        }
    })
    .await
    .expect("the phone was handed nothing new")
}

#[tokio::test]
async fn a_visit_on_the_way_is_shown_and_becomes_the_visit_in_progress() {
    const SET_OFF: &str = "platform.fieldservice:set_off_at";
    const STARTED: &str = "platform.fieldservice:started_at";
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let activity = controller.local_services().activity().clone();
    let boiler = visit_now(&controller, local.id, "Boiler at Maria's", json!({})).await;
    let radiator = visit_now(&controller, local.id, "Radiator", json!({})).await;

    // One switch for both: its words say so, and so does each label.
    turn(&controller, true).await;
    let status = activity.status(None);
    assert_eq!(status.activities.len(), 1, "{status:?}");
    let earlier = status.activities[0].earlier.as_ref().expect("on the way");
    assert_eq!(
        (earlier.label.as_str(), earlier.since_field.as_str()),
        ("On the way", SET_OFF)
    );
    assert_eq!(earlier.when_values, ["on_the_way"]);

    // On my way: the plugin's words and the time the member set off.
    let set_off = tap(&controller, local.id, &boiler, "on_my_way").await;
    let way = shown(&mut handle).await;
    assert_eq!(
        way,
        Showing {
            label: "On the way".into(),
            since: seconds(&set_off[SET_OFF]),
            arrival: None,
            stale_at: None,
            token: way.token.clone(),
        }
    );
    // Start, a while later: the very next thing the phone is handed is the
    // visit in progress, from its own start. Nothing comes in between.
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let started = tap(&controller, local.id, &boiler, "start").await;
    let working = after(&mut handle, &way).await.expect("no gap");
    assert_eq!(working.label, "Visit in progress");
    assert_eq!(working.since, seconds(&started[STARTED]));
    assert!(working.since > way.since);
    // A new token: one the member took off on the way comes back now.
    assert_ne!(working.token, way.token);

    // Another visit on the way: the one in progress stays, and is followed
    // by the other when it is done.
    let set_off = tap(&controller, local.id, &radiator, "on_my_way").await;
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(Some(working.clone())));
    tap(&controller, local.id, &boiler, "done").await;
    let next = after(&mut handle, &working).await.expect("the other");
    assert_eq!(
        (next.label.as_str(), next.since),
        ("On the way", seconds(&set_off[SET_OFF]))
    );
    controller
        .set_activity(None, Some("pt-PT".into()))
        .await
        .expect("language");
    let portuguese = after(&mut handle, &next).await.expect("still shown");
    assert_eq!(
        (portuguese.label.as_str(), &portuguese.token),
        ("A caminho", &next.token)
    );

    // Put back: nothing is shown. On my way again counts from then.
    move_to(&controller, local.id, &radiator, "scheduled").await;
    nothing(&mut handle).await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    let again = tap(&controller, local.id, &radiator, "on_my_way").await;
    let shown_again = shown(&mut handle).await;
    assert_eq!(shown_again.since, seconds(&again[SET_OFF]));
    assert!(shown_again.since > next.since);
    // Put back and set off again before the phone was told of either: the
    // new time all the same.
    activity.refresh().await;
    tokio::time::sleep(Duration::from_millis(1_100)).await;
    move_to(&controller, local.id, &radiator, "scheduled").await;
    let third = tap(&controller, local.id, &radiator, "on_my_way").await;
    activity.refresh().await;
    let current = activity.showing().flatten().expect("shown");
    assert_eq!(current.since, seconds(&third[SET_OFF]));
    // Cancelled: nothing.
    move_to(&controller, local.id, &radiator, "cancelled").await;
    nothing(&mut handle).await;

    // One left on the way since yesterday, and another set off to now: the
    // phone shows the one the member is on the way to.
    let yesterday = (chrono::Utc::now() - chrono::Duration::hours(26)).to_rfc3339();
    visit_now(
        &controller,
        local.id,
        "Forgotten",
        json!({"platform.fieldservice:status": "on_the_way", SET_OFF: yesterday}),
    )
    .await;
    let gutter = visit_now(&controller, local.id, "Gutter", json!({})).await;
    let set_off = tap(&controller, local.id, &gutter, "on_my_way").await;

    // Leaving for another app right after: what to show is read at once,
    // and the phone's answer is waited for, for a second and no longer.
    let left = std::time::Instant::now();
    activity.before_leaving().await;
    let waited = left.elapsed();
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(2),
        "{waited:?}"
    );
    let showing = activity.showing().flatten().expect("shown");
    assert_eq!(showing.since, seconds(&set_off[SET_OFF]));
    // A phone that has answered holds nobody.
    handle.handed(Some(showing));
    let left = std::time::Instant::now();
    activity.before_leaving().await;
    assert!(left.elapsed() < Duration::from_millis(800));
    turn(&controller, false).await;
    nothing(&mut handle).await;
    tokio::time::timeout(Duration::from_millis(500), activity.before_leaving())
        .await
        .expect("with it off there is nothing to wait for");
    controller.close_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_start_in_the_future_counts_as_now_and_a_blank_start_shows_nothing() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    turn(&controller, true).await;
    let before = chrono::Utc::now().timestamp();
    visit_now(
        &controller,
        local.id,
        "Tomorrow's clock",
        json!({
            "platform.fieldservice:status": "in_progress",
            "platform.fieldservice:started_at":
                (chrono::Utc::now() + chrono::Duration::hours(6)).to_rfc3339(),
        }),
    )
    .await;
    let showing = shown(&mut handle).await;
    let after = chrono::Utc::now().timestamp();
    assert!(
        (before..=after).contains(&showing.since),
        "a start in the future counts as now: {showing:?}"
    );
    // It keeps counting from there: reading it again a moment later does
    // not start the count again.
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let activity = controller.local_services().activity().clone();
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(Some(showing.clone())));
    controller.close_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_launch_that_finds_no_workspace_leaves_the_activity_until_the_app_is_seen() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    // Launched behind a locked phone, the app cannot tell what is open:
    // what to show is unknown, and the OS keeps what it holds.
    let activity = controller.local_services().activity().clone();
    assert_eq!(activity.showing(), None);
    activity.refresh().await;
    assert_eq!(activity.showing(), None);
    // In front of the member, unlocked, with nothing open: nothing is
    // shown.
    controller.activity_foreground().await;
    assert_eq!(activity.showing(), Some(None));
    controller.shut_down().await;
}

/// A signed-in member's replica with a visit in progress in it, as a sync
/// would have left it, and the member's session with the activity on.
struct Replica {
    session: StoredSession,
    visit: String,
    visit_version: i64,
    started: i64,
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

    fn installer(&self) -> ObjectCaller {
        ObjectCaller::plugin_installer(
            self.session.profile.workspace.id,
            self.session.profile.member.id,
            PLUGIN,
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
    let now = chrono::Utc::now();
    let started = now - chrono::Duration::minutes(42);
    let visit = as_member
        .create_record(
            VISIT,
            &body(json!({
                "name": "Boiler",
                "platform.fieldservice:job": job.public_id,
                "platform.fieldservice:scheduled_start": now.to_rfc3339(),
                "platform.fieldservice:status": "in_progress",
                "platform.fieldservice:started_at": started.to_rfc3339(),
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
        activity: ActivitySettings::default().turned(ACTIVITY, true),
        reminders: Default::default(),
        ways_from_here: false,
    };
    phone.vault.save(&session).await.expect("saved");
    Replica {
        session,
        visit: visit.public_id,
        visit_version: visit.version,
        started: started.timestamp(),
    }
}

#[tokio::test]
async fn sign_out_ends_the_activity_and_the_next_member_starts_with_it_off() {
    let phone = Phone::new();
    // A server that cannot be reached: the replica opens offline.
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    let showing = shown(&mut handle).await;
    assert_eq!(
        (showing.label.as_str(), showing.since),
        ("Visit in progress", replica.started)
    );
    controller.sign_out().await;
    nothing(&mut handle).await;
    // The setting went with the session: a shared phone starts off.
    assert!(phone.vault.load().await.expect("vault").is_none());
    assert!(controller.activity_settings().on.is_empty());
    let local = controller
        .create_local_with("Second", "Grace", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert!(controller.activity_settings().on.is_empty());
    let visit = visit_now(&controller, local.id, "Elsewhere", json!({})).await;
    tap(&controller, local.id, &visit, "start").await;
    let activity = controller.local_services().activity().clone();
    activity.refresh().await;
    assert_eq!(
        activity.showing(),
        Some(None),
        "another workspace starts with nothing shown"
    );
    controller.close_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_wipe_ends_the_activity() {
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
    let mut handle = lock_screen(&controller);
    // The sync loop's first request meets the refusal and wipes.
    controller.resume().await;
    // The workspace closes first; signed out comes once its files and the
    // stored session are deleted.
    tokio::time::timeout(Duration::from_secs(20), async {
        while controller.status().await.phase != Phase::SignedOut {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("wiped");
    nothing(&mut handle).await;
    assert_eq!(controller.local_services().activity().showing(), Some(None));
    assert!(phone.vault.load().await.expect("vault").is_none());
    controller.shut_down().await;
}

#[tokio::test]
async fn a_locked_lease_ends_the_activity() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    let first = shown(&mut handle).await;
    // The replica's own engine, over the same files, to set its lease.
    let (engine, files) = replica.engine(&phone, replica.member());
    let engine = engine.with_replica();
    // Half an hour of the hour's lease is left: the phone is handed the
    // label, the start, the moment the lease runs out, and the token, and
    // nothing else.
    let contact = chrono::Utc::now() - chrono::Duration::minutes(30);
    engine.record_contact_at(contact).await.expect("contact");
    controller.local_services().activity().refresh().await;
    assert_eq!(
        controller.local_services().activity().showing(),
        Some(Some(Showing {
            label: "Visit in progress".into(),
            since: replica.started,
            arrival: None,
            stale_at: Some((contact + chrono::Duration::hours(1)).timestamp()),
            token: first.token.clone(),
        }))
    );
    // The lease ran out: the replica locks, and nothing is shown.
    engine
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    controller.local_services().activity().refresh().await;
    nothing(&mut handle).await;
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

/// Nothing writes when a lease runs out: time does. The app notices by
/// itself, with no change and no call from the page.
#[tokio::test]
async fn a_lease_that_runs_out_while_the_app_is_open_ends_the_activity() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    // Three seconds of the hour's lease are left when the app opens.
    let (engine, files) = replica.engine(&phone, replica.member());
    engine
        .with_replica()
        .record_contact_at(chrono::Utc::now() - chrono::Duration::seconds(3_597))
        .await
        .expect("contact almost an hour ago");
    files.close_all().await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
    nothing(&mut handle).await;
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn quitting_the_app_leaves_the_activity_and_the_next_launch_ends_a_stale_one() {
    // Signed in.
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    let showing = shown(&mut handle).await;
    controller.shut_down().await;
    // The app is gone, the member is still signed in and the visit still
    // in progress: the phone still shows it.
    assert_eq!(
        controller.local_services().activity().showing(),
        Some(Some(showing.clone())),
        "quitting must not end the activity"
    );
    // The next launch finds the same visit and says so again.
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    assert_eq!(
        controller.local_services().activity().showing(),
        None,
        "nothing is said before the app knows what is true"
    );
    controller.resume().await;
    let again = shown(&mut handle).await;
    assert_eq!((again.label, again.since), (showing.label, showing.since));
    controller.shut_down().await;

    // The visit is done while the app is closed (as a sync would bring
    // it): the next launch says "nothing", which ends the stale activity.
    let (engine, files) = replica.engine(&phone, replica.member());
    engine
        .update_record(
            VISIT,
            &replica.visit,
            replica.visit_version,
            &body(json!({"platform.fieldservice:status": "done"})),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("done");
    files.close_all().await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    nothing(&mut handle).await;
    assert_eq!(controller.local_services().activity().showing(), Some(None));
    controller.sign_out().await;
    controller.shut_down().await;

    // A workspace on the phone only, left open when the app quits.
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let visit = visit_now(&controller, local.id, "Boiler", json!({})).await;
    tap(&controller, local.id, &visit, "start").await;
    turn(&controller, true).await;
    let showing = shown(&mut handle).await;
    controller.shut_down().await;
    assert_eq!(
        controller.local_services().activity().showing(),
        Some(Some(showing)),
        "quitting must not end a local workspace's activity"
    );
}

#[tokio::test]
async fn turning_it_off_ends_the_activity_even_when_the_workspace_cannot_be_read() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let visit = visit_now(&controller, local.id, "Boiler", json!({})).await;
    tap(&controller, local.id, &visit, "start").await;
    turn(&controller, true).await;
    shown(&mut handle).await;
    // The phone locked the workspace's file: no read of it succeeds, and
    // what is shown is left as it is.
    controller.suspend_local().await;
    controller.local_services().activity().refresh().await;
    assert!(matches!(
        controller.local_services().activity().showing(),
        Some(Some(_))
    ));
    turn(&controller, false).await;
    assert_eq!(
        controller.local_services().activity().showing(),
        Some(None),
        "off means nothing is shown, whatever can be read"
    );
    controller.resume_local().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_signed_in_members_activity_ends_when_its_record_is_deleted_reassigned_or_unreadable() {
    // The record is deleted.
    let phone = Phone::new();
    let replica_a = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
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
    nothing(&mut handle).await;
    // A tap on what the lock screen still shows opens nothing.
    handle.tapped();
    assert_eq!(
        controller
            .local_services()
            .activity()
            .next_open(Duration::from_millis(600))
            .await,
        None
    );
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;

    // The record is someone else's now.
    let phone = Phone::new();
    let replica_b = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
    let (engine, files) = replica_b.engine(&phone, replica_b.member());
    engine
        .change_owner(
            VISIT,
            &replica_b.visit,
            Uuid::now_v7(),
            replica_b.visit_version,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("reassigned");
    controller.local_change();
    nothing(&mut handle).await;
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;

    // The member may no longer read when it started: nothing is shown,
    // and there is nothing to turn on.
    let phone = Phone::new();
    let replica_c = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
    let (installer, files) = replica_c.engine(&phone, replica_c.installer());
    let mut hiding = field_service();
    hiding.permissions.push(plugin_contract::PermissionDecl {
        id: "platform.fieldservice.started_at.read".to_owned(),
        description: "Read when a visit started".to_owned(),
    });
    hiding
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .and_then(|object| {
            object
                .fields
                .iter_mut()
                .find(|field| field.name == "started_at")
        })
        .expect("started at")
        .read_permission = Some("platform.fieldservice.started_at.read".to_owned());
    installer
        .install_plugin_objects(&hiding, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("started at hidden");
    controller.local_change();
    nothing(&mut handle).await;
    assert!(controller
        .local_services()
        .activity()
        .status(None)
        .activities
        .is_empty());
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;

    // The plugin is disabled in the workspace.
    let phone = Phone::new();
    let replica_d = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
    let (installer, files) = replica_d.engine(&phone, replica_d.installer());
    installer
        .suspend_plugin_objects(PLUGIN, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("out of service");
    controller.local_change();
    nothing(&mut handle).await;
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_launch_behind_a_locked_phone_shows_again_once_the_app_is_seen() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    // The phone is locked: the keychain cannot be read, so nothing opens.
    phone
        .vault
        .locked
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    let activity = controller.local_services().activity().clone();
    assert_eq!(activity.showing(), None, "the activity is left alone");
    // The member taps the activity, which unlocks the phone and brings
    // the app in front.
    handle.tapped();
    phone
        .vault
        .locked
        .store(false, std::sync::atomic::Ordering::SeqCst);
    controller.activity_foreground().await;
    assert_eq!(controller.status().await.phase, Phase::Ready);
    let showing = shown(&mut handle).await;
    assert_eq!(showing.label, "Visit in progress");
    // Their tap waited for the workspace.
    assert_eq!(
        activity.next_open(Duration::from_secs(5)).await.as_deref(),
        Some(VISIT)
    );
    // Coming forward hands the same activity again: only then can the
    // phone start it, or start it again after its own limit ended it.
    controller.activity_foreground().await;
    let again = tokio::time::timeout(Duration::from_secs(5), handle.changed())
        .await
        .expect("handed again")
        .expect("running");
    assert_eq!(again, Some(showing));
    controller.sign_out().await;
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

/// Two reads at once: one that began while the record was in progress and
/// is slow, and one that began after it was gone. Whatever order they
/// finish in, the phone ends with nothing shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_read_begun_before_the_record_ended_never_shows_it_again() {
    use std::sync::atomic::Ordering;
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let clock = Arc::new(SlowClock::default());
    let reads = clock.clone();
    let service =
        ActivityService::with_plugins(Arc::new(move || reads.now()), vec![field_service()]);
    service.set_settings(ActivitySettings::default().turned(ACTIVITY, true));
    service.opened(engine.clone());
    until("the record in progress is shown", || {
        matches!(service.showing(), Some(Some(_)))
    })
    .await;
    // A read begins, finds the record in progress, and is slow.
    clock.hold.store(true, Ordering::SeqCst);
    let slow = tokio::spawn({
        let service = service.clone();
        async move { service.refresh().await }
    });
    until("the slow read has read", || {
        clock.held.load(Ordering::SeqCst)
    })
    .await;
    // The record ends, and a second read begins after that.
    engine
        .delete_record(
            VISIT,
            &replica.visit,
            replica.visit_version,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("deleted");
    let later = tokio::spawn({
        let service = service.clone();
        async move { service.refresh().await }
    });
    tokio::time::sleep(Duration::from_millis(600)).await;
    clock.release();
    slow.await.expect("slow read");
    later.await.expect("later read");
    assert_eq!(service.showing(), Some(None));
    service.closed();
    service.drained().await;
    files.close_all().await;
}

/// Two declarations, one of them shown. Turning that one off ends what
/// the phone shows even when the workspace cannot be read, with the other
/// still on.
#[tokio::test]
async fn turning_off_the_declaration_shown_ends_it_with_another_still_on() {
    const OTHER: &str = "platform.fieldservice:second";
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let mut plugin = field_service();
    let mut second = plugin.progress_activities[0].clone();
    second.name = "second".into();
    plugin.progress_activities.push(second);
    let service = ActivityService::with_plugins(Arc::new(chrono::Utc::now), vec![plugin]);
    service.set_settings(ActivitySettings::default().turned(OTHER, true));
    service.opened(engine);
    until("the record in progress is shown", || {
        matches!(service.showing(), Some(Some(_)))
    })
    .await;
    // The phone locked the workspace's file: no read succeeds, and what
    // is shown is left as it is.
    files.suspend().await;
    service.refresh().await;
    assert!(matches!(service.showing(), Some(Some(_))));
    // The member turns the one shown off, and the other on.
    service.set_settings(ActivitySettings::default().turned(ACTIVITY, true));
    service.refresh().await;
    assert_eq!(service.showing(), Some(None));
    files.resume().await;
    service.closed();
    service.drained().await;
    files.close_all().await;
}

/// The device keeps a bounded list of what is on: one more is refused
/// with its own code, never dropped while the answer says it was kept.
#[tokio::test]
async fn one_more_than_the_device_keeps_is_refused_not_dropped() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let mut session = replica.session.clone();
    session.activity = (0..16).fold(ActivitySettings::default(), |settings, n| {
        settings.turned(&format!("example.plugin:activity_{n:02}"), true)
    });
    assert_eq!(session.activity.on.len(), 16);
    phone.vault.save(&session).await.expect("saved");
    let controller = phone.launch();
    controller.resume().await;
    let refused = controller.set_activity(Some((ACTIVITY, true)), None).await;
    assert_eq!(refused, Err(ActivitySettingsError::TooMany));
    assert_eq!(ActivitySettingsError::TooMany.code(), "activity.too_many");
    assert!(!controller.activity_settings().is_on(ACTIVITY));
    // One already on can be turned off, and then there is room.
    controller
        .set_activity(Some(("example.plugin:activity_00", false)), None)
        .await
        .expect("turned off");
    controller
        .set_activity(Some((ACTIVITY, true)), None)
        .await
        .expect("turned on");
    controller.sign_out().await;
    controller.shut_down().await;
}

/// The plugin is taken out of service in the workspace: what the phone
/// shows for it ends.
#[tokio::test]
async fn disabling_the_plugin_ends_the_activity() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;
    let (installer, files) = replica.engine(&phone, replica.installer());
    installer
        .suspend_plugin_objects(PLUGIN, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("out of service");
    controller.local_change();
    nothing(&mut handle).await;
    assert!(controller
        .local_services()
        .activity()
        .status(None)
        .activities
        .is_empty());
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

/// The member opens another workspace on the phone: what the phone showed
/// for the first ends when it closes, and the second, where the member
/// never turned it on, shows nothing even with a record in progress.
#[tokio::test]
async fn opening_another_local_workspace_ends_the_activity() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = lock_screen(&controller);
    let first = controller
        .create_local_with("First", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let visit = visit_now(&controller, first.id, "Boiler", json!({})).await;
    tap(&controller, first.id, &visit, "start").await;
    turn(&controller, true).await;
    shown(&mut handle).await;
    controller.close_local().await;
    nothing(&mut handle).await;
    let second = controller
        .create_local_with("Second", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert!(controller.activity_settings().on.is_empty());
    let elsewhere = visit_now(&controller, second.id, "Elsewhere", json!({})).await;
    tap(&controller, second.id, &elsewhere, "start").await;
    let activity = controller.local_services().activity().clone();
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(None));
    controller.close_local().await;
    controller.shut_down().await;
}

/// The web shell follows the page's language on its own, so a change of
/// language can overlap the member turning the activity off: it never
/// brings back what they turned off.
#[tokio::test]
async fn a_language_change_during_a_turn_off_does_not_turn_it_on_again() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    shown(&mut handle).await;

    // Turning it off is still being saved when the language changes.
    phone
        .vault
        .slow
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let off = tokio::spawn({
        let controller = controller.clone();
        async move { controller.set_activity(Some((ACTIVITY, false)), None).await }
    });
    phone.vault.saving.notified().await;
    let language = tokio::spawn({
        let controller = controller.clone();
        async move { controller.set_activity(None, Some("pt-PT".into())).await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    phone.vault.go_on.notify_one();
    off.await.expect("ran").expect("saved");
    language.await.expect("ran").expect("saved");

    let settings = controller.activity_settings();
    assert!(settings.on.is_empty(), "{settings:?}");
    assert_eq!(settings.language.as_deref(), Some("pt-PT"));
    let stored = phone.vault.load().await.expect("vault").expect("session");
    assert_eq!(stored.activity, settings);
    assert_eq!(controller.local_services().activity().showing(), Some(None));
    controller.shut_down().await;
}

/// The member's profile can change while the workspace stays open: it gets
/// an engine for the member as they are now. The record shown stays the
/// one shown, so an activity they swiped away stays away; one they may no
/// longer read ends.
#[tokio::test]
async fn a_new_engine_for_the_same_member_keeps_the_token_and_rechecks_the_record() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = lock_screen(&controller);
    controller.resume().await;
    let first = shown(&mut handle).await;
    let activity = controller.local_services().activity().clone();
    let (same, files) = replica.engine(&phone, replica.member());
    activity.opened(same);
    activity.refresh().await;
    let again = activity.showing().flatten().expect("still shown");
    assert_eq!(again.token, first.token);
    assert_eq!(again.since, first.since);

    let profile = &replica.session.profile;
    let without = ObjectCaller::new(
        profile.workspace.id,
        profile.member.id,
        BTreeSet::new(),
        Vec::new(),
    );
    let (less, fewer_files) = replica.engine(&phone, without);
    activity.opened(less);
    activity.refresh().await;
    assert_eq!(activity.showing(), Some(None));
    files.close_all().await;
    fewer_files.close_all().await;
    controller.shut_down().await;
}

/// Turning it off ends the activity at once, not after a read that was
/// already running, and that read never shows it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_it_off_during_a_slow_read_ends_the_activity_at_once() {
    use std::sync::atomic::Ordering;
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let clock = Arc::new(SlowClock::default());
    let reads = clock.clone();
    let service =
        ActivityService::with_plugins(Arc::new(move || reads.now()), vec![field_service()]);
    let on = ActivitySettings::default().turned(ACTIVITY, true);
    service.set_settings(on.clone());
    service.opened(engine);
    until("the record in progress is shown", || {
        matches!(service.showing(), Some(Some(_)))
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
    service.set_settings(on.turned(ACTIVITY, false));
    let at_once = seen.borrow_and_update().clone();
    clock.release();
    slow.await.expect("slow read");
    assert_eq!(at_once, Some(None), "off counts at once");
    service.refresh().await;
    assert_eq!(service.showing(), Some(None));
    assert!(
        !seen.has_changed().expect("running"),
        "nothing was shown after it was off"
    );
    service.closed();
    files.close_all().await;
}

/// A read that fails right after a cold open is tried again, and the tap is
/// still there for the page's next request. A tap with everything off opens
/// nothing, now or later.
#[tokio::test]
async fn a_tap_outlives_a_read_that_failed() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let service = ActivityService::with_plugins(Arc::new(chrono::Utc::now), vec![field_service()]);
    service.set_settings(replica.session.activity.clone());
    files.suspend().await;
    service.opened(engine);
    service.tapped();
    // Nothing can be read for the whole of the first request.
    assert_eq!(service.next_open(Duration::from_millis(700)).await, None);
    let page = tokio::spawn({
        let service = service.clone();
        async move { service.next_open(Duration::from_secs(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    files.resume().await;
    let answer = page.await.expect("ran");

    files.suspend().await;
    service.set_settings(ActivitySettings::default());
    service.tapped();
    let off = service.next_open(Duration::from_millis(300)).await;
    files.resume().await;
    service.set_settings(replica.session.activity.clone());
    let afterwards = service.next_open(Duration::from_millis(300)).await;
    service.closed();
    service.drained().await;
    files.close_all().await;
    assert_eq!(answer.as_deref(), Some(VISIT));
    assert_eq!((off, afterwards), (None, None));
}
