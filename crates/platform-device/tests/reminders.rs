//! Reminders through the real controller (ADR 0054 §2, §3, §5): which
//! notices the phone holds follows the member's own setting and their own
//! records ahead, in a workspace that lives only on the phone exactly as
//! in a signed-in one. The phone is handed texts, times and ids made of a
//! token and nothing else, and it holds nothing after the workspace is
//! closed, deleted, signed out of or wiped, after its lease locks, or once
//! the member turns it off.

use axum::routing::post;
use chrono::{DateTime, Utc};
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LoopbackRedirects, MemoryLocalKeys,
    MemoryLocalWorkspaces, MemoryVault, Phase, ProfileMember, ProfileWorkspace, Services,
    SessionVault, StoredSession, WakeOutcome,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::reminders::{
    Notice, Notices, ReminderHandle, ReminderService, ReminderSettings, ReminderSettingsError,
};
use platform_device::{device_databases, MemoryKeys};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const START: &str = "platform.fieldservice:scheduled_start";
const REMINDER: &str = "platform.fieldservice:next_visit";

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
    locked: AtomicBool,
    /// While set, a save waits here once it has begun.
    slow: AtomicBool,
    saving: tokio::sync::Notify,
    go_on: tokio::sync::Notify,
    /// While set, a save fails.
    refuses: AtomicBool,
}

#[async_trait::async_trait]
impl SessionVault for LockableVault {
    async fn load(&self) -> Result<Option<StoredSession>, platform_device::app::VaultError> {
        if self.locked.load(Ordering::SeqCst) {
            return Err(platform_device::app::VaultError(
                "the phone is locked".into(),
            ));
        }
        self.inner.load().await
    }

    async fn save(&self, session: &StoredSession) -> Result<(), platform_device::app::VaultError> {
        if self.slow.swap(false, Ordering::SeqCst) {
            self.saving.notify_one();
            self.go_on.notified().await;
        }
        if self.refuses.load(Ordering::SeqCst) {
            return Err(platform_device::app::VaultError("no room".into()));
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
fn notices(controller: &Controller) -> ReminderHandle {
    controller
        .grant(&PluginDeclaration::new("notices", &["device.notices"]).expect("declared"))
        .notices()
        .expect("granted")
}

fn service(controller: &Controller) -> ReminderService {
    controller.local_services().reminders().clone()
}

/// Waits until the phone is handed notices that pass `check`, says it
/// holds them and answers them.
async fn handed(handle: &mut ReminderHandle, check: impl Fn(&Notices) -> bool) -> Notices {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let handed = handle.changed().await.expect("the app is running");
            handle.holds(handed.change);
            if check(&handed.notices) {
                return handed.notices;
            }
        }
    })
    .await
    .expect("the phone was never handed such notices")
}

/// Waits until the phone is handed `count` pending notices.
async fn pending(handle: &mut ReminderHandle, count: usize) -> Vec<Notice> {
    handed(handle, |notices| notices.pending.len() == count)
        .await
        .pending
}

/// Waits until the phone is told to hold nothing at all.
async fn nothing(handle: &mut ReminderHandle) {
    handed(handle, |notices| *notices == Notices::default()).await;
}

/// Now, to the minute below: the pages' times are to the minute.
fn this_minute() -> DateTime<Utc> {
    DateTime::from_timestamp(Utc::now().timestamp().div_euclid(60) * 60, 0).expect("time")
}

fn in_minutes(minutes: i64) -> DateTime<Utc> {
    this_minute() + chrono::Duration::minutes(minutes)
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

/// A job and a scheduled visit at `start`, through the bridge.
async fn visit_at(
    controller: &Controller,
    workspace: Uuid,
    name: &str,
    start: DateTime<Utc>,
) -> Value {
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
            "platform.fieldservice:address": {
                "line1": "Rua das Flores 12", "locality": "Lisboa", "country": "PT",
            },
            START: start.to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    visit
}

/// Changes a visit's values, through the bridge.
async fn change(controller: &Controller, workspace: Uuid, visit: &Value, values: Value) {
    let path = format!(
        "{}/{}",
        visits(workspace),
        visit["id"].as_str().expect("id")
    );
    let (_, current) = call(controller, "GET", &path, None).await;
    let mut body = values;
    body["expected_version"] = current["version"].clone();
    let (status, after) = call(controller, "PATCH", &path, Some(body)).await;
    assert_eq!(status, 200, "{after}");
}

async fn turn(controller: &Controller, on: bool) {
    controller
        .change_reminder_settings(|kept| Ok(kept.clone().turned(REMINDER, on)))
        .await
        .expect("saved");
}

/// A signed-in member's replica with a visit two hours from now in it, as a sync
/// would have left it, and the member's session with the reminder on.
struct Replica {
    session: StoredSession,
    visit: String,
    visit_version: i64,
    start: DateTime<Utc>,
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
    let start = in_minutes(120);
    let visit = as_member
        .create_record(
            VISIT,
            &body(json!({
                "name": "Boiler",
                "platform.fieldservice:job": job.public_id,
                START: start.to_rfc3339(),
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
        reminders: ReminderSettings::default().turned(REMINDER, true),
        ways_from_here: false,
    };
    phone.vault.save(&session).await.expect("saved");
    Replica {
        session,
        visit: visit.public_id,
        visit_version: visit.version,
        start,
    }
}

/// A clock that stops whoever reads it once `hold` more have, until
/// `release` is called. A refresh reads it twice: before it reads the
/// records, and once it has.
#[derive(Default)]
struct SlowClock {
    hold: AtomicUsize,
    held: AtomicBool,
    released: (std::sync::Mutex<bool>, std::sync::Condvar),
}

impl SlowClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        let counted = self
            .hold
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            });
        if counted == Ok(1) {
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

#[tokio::test]
async fn a_workspace_on_the_phone_only_is_reminded_of_the_members_visits_ahead() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = notices(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    let reminders = service(&controller);
    let start = in_minutes(120);
    let boiler = visit_at(&controller, local.id, "Boiler at Maria's", start).await;

    // Off until the member turns it on.
    assert!(controller.reminder_settings().on.is_empty());
    reminders.refresh().await;
    assert_eq!(reminders.notices(), Some(Notices::default()));
    let offered = reminders.offered(None);
    assert_eq!(offered.len(), 1);
    assert!(!offered[0].enabled && reminders.offers(REMINDER));
    assert_eq!(offered[0].setting, "Remind me before my next job");
    assert_eq!(offered[0].text, "Your next job starts in 30 minutes");
    assert_eq!(
        reminders.offered(Some("pt"))[0].text,
        "O seu próximo trabalho começa daqui a 30 minutos"
    );

    // Turned on: exactly what the OS is handed is the plugin's text, the
    // time, and an id of a token, a mark of the words and that time.
    turn(&controller, true).await;
    let first = pending(&mut handle, 1).await.remove(0);
    let at = start.timestamp() - 30 * 60;
    assert_eq!(
        (first.text.as_str(), first.at),
        ("Your next job starts in 30 minutes", at)
    );
    let parts: Vec<&str> = first.id.split('.').collect();
    let [token, words, time] = parts[..] else {
        panic!("not an id: {}", first.id);
    };
    assert_eq!(time, at.to_string());
    assert!(words.len() == 16 && words.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(token.len() == 32 && token.chars().all(|c| c.is_ascii_hexdigit()));
    let said = format!("{} {}", first.id, first.text);
    for private in [
        "Boiler",
        "Maria",
        "Rua das Flores",
        "scheduled",
        boiler["id"].as_str().expect("id"),
        &local.id.to_string(),
    ] {
        assert!(!said.contains(private), "{said}");
    }
    // Nor does a log of it say more than that there is one.
    assert!(!format!("{first:?}").contains(token));

    // Another at the same time shares its notice; one ten minutes from now
    // is too soon for a notice thirty minutes before.
    let twin = visit_at(&controller, local.id, "Twin", start).await;
    let soon = visit_at(&controller, local.id, "Soon", in_minutes(10)).await;
    let both = handed(&mut handle, |notices| !notices.shown.is_empty()).await;
    assert_eq!(both.pending, std::slice::from_ref(&first));
    assert_eq!(both.shown.len(), 1);
    change(
        &controller,
        local.id,
        &soon,
        json!({"platform.fieldservice:status": "cancelled"}),
    )
    .await;
    handed(&mut handle, |notices| notices.shown.is_empty()).await;

    // Moved, then on the way, then cancelled: the notice follows.
    change(
        &controller,
        local.id,
        &twin,
        json!({"platform.fieldservice:status": "cancelled"}),
    )
    .await;
    let later = in_minutes(200);
    change(
        &controller,
        local.id,
        &boiler,
        json!({START: later.to_rfc3339(), "platform.fieldservice:status": "on_the_way"}),
    )
    .await;
    let moved = handed(&mut handle, |notices| {
        notices.pending.len() == 1 && notices.pending[0].at != at
    })
    .await;
    assert_eq!(moved.pending[0].at, later.timestamp() - 30 * 60);
    assert_ne!(moved.pending[0].id, first.id);

    // The lead time and the language change every notice.
    controller
        .change_reminder_settings(|kept| {
            let mut settings = kept.clone().leading(45);
            settings.language = Some("pt-PT".into());
            Ok(settings)
        })
        .await
        .expect("saved");
    let changed = handed(&mut handle, |notices| {
        notices
            .pending
            .first()
            .is_some_and(|notice| notice.at == later.timestamp() - 45 * 60)
    })
    .await;
    assert_eq!(
        changed.pending[0].text,
        "O seu próximo trabalho começa daqui a 45 minutos"
    );
    change(
        &controller,
        local.id,
        &boiler,
        json!({"platform.fieldservice:status": "cancelled"}),
    )
    .await;
    nothing(&mut handle).await;

    // The setting stays with this workspace across a close; another one
    // starts with it off, and closing one clears its notices.
    visit_at(&controller, local.id, "Again", start).await;
    pending(&mut handle, 1).await;
    controller.close_local().await;
    nothing(&mut handle).await;
    let other = controller
        .create_local_with("Second", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    assert_eq!(controller.reminder_settings(), ReminderSettings::default());
    visit_at(&controller, other.id, "Elsewhere", start).await;
    reminders.refresh().await;
    assert_eq!(reminders.notices(), Some(Notices::default()));
    controller.close_local().await;
    controller.open_local(local.id).await.expect("reopened");
    assert_eq!(controller.reminder_settings().lead(), 45);
    let again = pending(&mut handle, 1).await;
    assert!(again[0].id.starts_with(token), "the same workspace's token");

    // The plugin disabled, then enabled, then the workspace deleted.
    controller
        .set_local_plugins(&[(PLUGIN.to_owned(), false)])
        .await
        .expect("disabled");
    nothing(&mut handle).await;
    assert!(reminders.offered(None).is_empty());
    controller
        .set_local_plugins(&[(PLUGIN.to_owned(), true)])
        .await
        .expect("enabled");
    pending(&mut handle, 1).await;
    controller.delete_local(local.id).await.expect("deleted");
    nothing(&mut handle).await;
    controller.shut_down().await;
}

#[tokio::test]
async fn sign_out_clears_the_notices_and_keeps_no_setting() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    let held = pending(&mut handle, 1).await;
    assert_eq!(held[0].at, replica.start.timestamp() - 30 * 60);
    controller.sign_out().await;
    nothing(&mut handle).await;
    assert!(phone.vault.load().await.expect("vault").is_none());
    assert_eq!(controller.reminder_settings(), ReminderSettings::default());
    controller.shut_down().await;
}

/// A server that is down until `revoked` is set, and then refuses the
/// device and asks for its copy to be wiped.
async fn revoking_server(revoked: Arc<AtomicBool>) -> String {
    let app = axum::Router::new().route(
        "/oauth/token",
        post(move || {
            let revoked = revoked.clone();
            async move {
                if revoked.load(Ordering::SeqCst) {
                    (
                        axum::http::StatusCode::BAD_REQUEST,
                        axum::Json(json!({"error": "invalid_grant", "wipe": true})),
                    )
                } else {
                    (
                        axum::http::StatusCode::SERVICE_UNAVAILABLE,
                        axum::Json(json!({"error": "temporarily_unavailable"})),
                    )
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[tokio::test]
async fn a_wipe_met_by_the_sync_loop_clears_the_notices_the_phone_holds() {
    let revoked = Arc::new(AtomicBool::new(false));
    let server = revoking_server(revoked.clone()).await;
    let phone = Phone::new();
    replica(&phone, server).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    pending(&mut handle, 1).await;
    revoked.store(true, Ordering::SeqCst);
    // The loop's next step meets the refusal.
    controller.local_change();
    // The workspace closes first; signed out comes once its files and the
    // stored session are deleted.
    tokio::time::timeout(Duration::from_secs(60), async {
        while controller.status().await.phase != Phase::SignedOut {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("wiped");
    nothing(&mut handle).await;
    assert_eq!(service(&controller).notices(), Some(Notices::default()));
    assert!(phone.vault.load().await.expect("vault").is_none());
    controller.shut_down().await;
}

/// A wake in the background that wipes the device, as the shell runs one:
/// the phone has cleared the notices by the time the wake says it is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_background_wake_that_wipes_ends_with_the_notices_cleared() {
    let revoked = Arc::new(AtomicBool::new(false));
    let server = revoking_server(revoked.clone()).await;
    let phone = Phone::new();
    replica(&phone, server).await;
    let controller = phone.launch();
    // Syncing waits, so the wake is what meets the refusal.
    controller.set_sync_on_mobile_data(false);
    controller.set_network(true);
    let mut handle = notices(&controller);
    // The native half: slow to clear, and it says what it holds only once
    // it does.
    let holds = Arc::new(std::sync::Mutex::new(Notices::default()));
    tokio::spawn({
        let holds = holds.clone();
        async move {
            while let Ok(next) = handle.changed().await {
                tokio::time::sleep(Duration::from_millis(200)).await;
                *holds.lock().expect("holds") = next.notices;
                handle.holds(next.change);
            }
        }
    });
    controller.resume().await;
    until("the phone holds a notice", || {
        holds.lock().expect("holds").pending.len() == 1
    })
    .await;
    revoked.store(true, Ordering::SeqCst);
    assert_eq!(
        controller.wake(Duration::from_secs(20)).await,
        Ok(WakeOutcome::Wiped)
    );
    controller.reminders_handed(Duration::from_secs(10)).await;
    assert_eq!(*holds.lock().expect("holds"), Notices::default());
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    controller.shut_down().await;
}

#[tokio::test]
async fn no_notice_comes_after_the_lease_and_a_locked_one_clears_them_all() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    // The hour's lease runs out before the notice an hour and a half from
    // now, so there is none; a notice ten minutes from now there is.
    let (engine, files) = replica.engine(&phone, replica.member());
    let engine = engine.with_replica();
    engine.record_contact_at(Utc::now()).await.expect("contact");
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    nothing(&mut handle).await;
    engine
        .update_record(
            VISIT,
            &replica.visit,
            replica.visit_version,
            &body(json!({START: in_minutes(41).to_rfc3339()})),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("moved");
    controller.local_change();
    pending(&mut handle, 1).await;
    engine
        .record_contact_at(Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    controller.reminders_foreground().await;
    nothing(&mut handle).await;
    files.close_all().await;
    controller.sign_out().await;
    controller.shut_down().await;
}

/// Quitting leaves what the phone holds, and so does a launch until it
/// knows what is open. A record done meanwhile is cleared by the launch.
#[tokio::test]
async fn quitting_and_a_locked_phone_leave_the_notices_and_the_next_launch_clears_a_stale_one() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    let held = pending(&mut handle, 1).await;
    controller.shut_down().await;
    let kept = service(&controller).notices().expect("known");
    assert_eq!(kept.pending, held, "quitting must not clear them");

    // Launched behind a locked phone: nothing is said until it is seen.
    phone.vault.locked.store(true, Ordering::SeqCst);
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    assert_eq!(service(&controller).notices(), None);
    // The member taps the notice, which unlocks the phone.
    handle.tapped(&held[0].id);
    phone.vault.locked.store(false, Ordering::SeqCst);
    controller.reminders_foreground().await;
    assert_eq!(controller.status().await.phase, Phase::Ready);
    // The same id: the OS keeps the one it has.
    assert_eq!(pending(&mut handle, 1).await, held);
    let reminders = service(&controller);
    assert_eq!(
        reminders.next_open(Duration::from_secs(5)).await.as_deref(),
        Some(VISIT)
    );
    assert_eq!(reminders.next_open(Duration::from_millis(200)).await, None);
    // Coming forward hands the same over again.
    controller.reminders_foreground().await;
    let again = tokio::time::timeout(Duration::from_secs(5), handle.changed())
        .await
        .expect("handed again")
        .expect("running");
    assert_eq!(again.notices.pending, held);
    controller.shut_down().await;

    let (engine, files) = replica.engine(&phone, replica.member());
    engine
        .delete_record(
            VISIT,
            &replica.visit,
            replica.visit_version,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("deleted");
    files.close_all().await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    nothing(&mut handle).await;
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn a_launch_with_no_workspace_clears_only_once_the_app_is_seen() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let reminders = service(&controller);
    assert_eq!(reminders.notices(), None);
    controller.reminders_foreground().await;
    assert_eq!(reminders.notices(), Some(Notices::default()));
    controller.shut_down().await;
}

/// A tap on a notice of another workspace, or of one since turned off,
/// opens nothing.
#[tokio::test]
async fn a_tap_opens_a_list_only_for_this_workspaces_notices() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    let held = pending(&mut handle, 1).await.remove(0);
    let reminders = service(&controller);
    let opens = |id: String| {
        let (handle, reminders) = (&handle, &reminders);
        async move {
            handle.tapped(&id);
            reminders.next_open(Duration::from_millis(300)).await
        }
    };
    let (token, rest) = held.id.split_once('.').expect("id");
    let words = rest.split_once('.').expect("id").0;
    let stranger = format!("{}.{rest}", "0".repeat(32));
    assert_eq!(opens(stranger).await, None);
    assert_eq!(opens("nonsense".into()).await, None);
    // Its record has started since: the notice still says what it is for.
    assert_eq!(
        opens(format!(
            "{token}.{words}.{}",
            replica.start.timestamp() - 7_200
        ))
        .await
        .as_deref(),
        Some(VISIT)
    );
    turn(&controller, false).await;
    assert_eq!(opens(held.id.clone()).await, None);
    controller.sign_out().await;
    controller.shut_down().await;
}

#[tokio::test]
async fn turning_it_off_clears_the_notices_even_when_the_workspace_cannot_be_read() {
    let phone = Phone::new();
    let controller = phone.launch();
    controller.resume().await;
    let mut handle = notices(&controller);
    let local = controller
        .create_local_with("Tuga", "Ada", &[PLUGIN.to_owned()])
        .await
        .expect("created");
    visit_at(&controller, local.id, "Boiler", in_minutes(120)).await;
    turn(&controller, true).await;
    let held = pending(&mut handle, 1).await;
    controller.suspend_local().await;
    let reminders = service(&controller);
    reminders.refresh().await;
    assert_eq!(reminders.notices().expect("known").pending, held);
    turn(&controller, false).await;
    assert_eq!(reminders.notices(), Some(Notices::default()));
    controller.resume_local().await;
    controller.shut_down().await;
}

/// The phone cannot keep the setting: it stays as it was, in force and in
/// the session, and the notices with it.
#[tokio::test]
async fn a_setting_that_cannot_be_saved_changes_nothing() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    let held = pending(&mut handle, 1).await;
    let before = controller.reminder_settings();
    phone.vault.refuses.store(true, Ordering::SeqCst);
    assert_eq!(
        controller
            .change_reminder_settings(|kept| Ok(kept.clone().turned(REMINDER, false)))
            .await,
        Err(ReminderSettingsError::NotSaved)
    );
    phone.vault.refuses.store(false, Ordering::SeqCst);
    assert_eq!(controller.reminder_settings(), before);
    assert_eq!(service(&controller).notices().expect("known").pending, held);
    // The next change starts from what was kept, not from the lost one.
    controller
        .change_reminder_settings(|kept| Ok(kept.clone().leading(15)))
        .await
        .expect("saved");
    let after = controller.reminder_settings();
    assert!(after.is_on(REMINDER) && after.lead() == 15);
    let stored = phone.vault.load().await.expect("vault").expect("session");
    assert_eq!(stored.reminders, after);
    controller.sign_out().await;
    // Nobody is signed in: there is nothing to keep it with.
    assert_eq!(
        controller
            .change_reminder_settings(|kept| Ok(kept.clone().leading(45)))
            .await,
        Err(ReminderSettingsError::NoWorkspace)
    );
    controller.shut_down().await;
}

#[tokio::test]
async fn a_language_change_during_a_turn_off_does_not_turn_it_on_again() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    pending(&mut handle, 1).await;
    phone.vault.slow.store(true, Ordering::SeqCst);
    let off = tokio::spawn({
        let controller = controller.clone();
        async move { turn(&controller, false).await }
    });
    phone.vault.saving.notified().await;
    let language = tokio::spawn({
        let controller = controller.clone();
        async move {
            controller
                .change_reminder_settings(|kept| {
                    let mut settings = kept.clone();
                    settings.language = Some("pt-PT".into());
                    Ok(settings)
                })
                .await
        }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    phone.vault.go_on.notify_one();
    off.await.expect("ran");
    language.await.expect("ran").expect("saved");
    let settings = controller.reminder_settings();
    assert!(settings.on.is_empty(), "{settings:?}");
    assert_eq!(settings.language.as_deref(), Some("pt-PT"));
    let stored = phone.vault.load().await.expect("vault").expect("session");
    assert_eq!(stored.reminders, settings);
    assert_eq!(service(&controller).notices(), Some(Notices::default()));
    controller.shut_down().await;
}

/// A read that began before a record was deleted, or before the member
/// turned the reminder off, and is slow, never brings a notice back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_read_never_brings_back_what_was_cleared_meanwhile() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let on = ReminderSettings::default().turned(REMINDER, true);
    for turned_off in [true, false] {
        let clock = Arc::new(SlowClock::default());
        let reads = clock.clone();
        let service =
            ReminderService::with_plugins(Arc::new(move || reads.now()), vec![field_service()]);
        service.set_settings(on.clone());
        service.opened(engine.clone());
        let holds = |service: &ReminderService| {
            service
                .notices()
                .is_some_and(|notices| !notices.pending.is_empty())
        };
        until("a notice is pending", || holds(&service)).await;
        // The second look at the clock: the records are already read.
        clock.hold.store(2, Ordering::SeqCst);
        let slow = tokio::spawn({
            let service = service.clone();
            async move { service.refresh().await }
        });
        until("the slow read has read", || {
            clock.held.load(Ordering::SeqCst)
        })
        .await;
        let mut at_once = None;
        let later = if turned_off {
            service.set_settings(on.clone().turned(REMINDER, false));
            at_once = service.notices();
            None
        } else {
            engine
                .delete_record(
                    VISIT,
                    &replica.visit,
                    replica.visit_version,
                    MutationContext::new(Uuid::now_v7()),
                )
                .await
                .expect("deleted");
            let service = service.clone();
            Some(tokio::spawn(async move { service.refresh().await }))
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        clock.release();
        slow.await.expect("slow read");
        if let Some(later) = later {
            later.await.expect("later read");
        } else {
            assert_eq!(at_once, Some(Notices::default()), "off counts at once");
        }
        assert_eq!(service.notices(), Some(Notices::default()));
        service.closed();
        service.drained().await;
    }
    files.close_all().await;
}

/// The member's profile can change while the workspace stays open: what
/// the phone holds stays until it is read as they are now. Another
/// member's workspace over the same service starts clean at once, even
/// with none open in between.
#[tokio::test]
async fn a_new_engine_keeps_the_notices_of_the_same_member_only() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let service = ReminderService::with_plugins(Arc::new(Utc::now), vec![field_service()]);
    service.set_settings(replica.session.reminders.clone());
    service.opened(engine.clone());
    service.refresh().await;
    let held = service.notices().expect("known");
    assert_eq!(held.pending.len(), 1);
    service.opened(engine);
    assert_eq!(service.notices(), Some(held.clone()));
    service.detached();
    assert_eq!(service.notices(), Some(held));
    let (other, more_files) = replica.engine(
        &phone,
        ObjectCaller::new(
            replica.session.profile.workspace.id,
            Uuid::now_v7(),
            BTreeSet::new(),
            Vec::new(),
        ),
    );
    service.opened(other);
    assert_eq!(service.notices(), Some(Notices::default()));
    service.closed();
    service.drained().await;
    files.close_all().await;
    more_files.close_all().await;
}

/// An app woken in the background waits for the phone to hold what
/// changed, and never longer than it is given.
#[tokio::test]
async fn a_background_wake_waits_for_the_phone_to_hold_the_notices() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    controller.resume().await;
    // No native half: nobody to wait for.
    let begun = tokio::time::Instant::now();
    controller.reminders_handed(Duration::from_secs(10)).await;
    assert!(begun.elapsed() < Duration::from_secs(5));

    let mut handle = notices(&controller);
    let begun = tokio::time::Instant::now();
    controller
        .reminders_handed(Duration::from_millis(400))
        .await;
    assert!(
        begun.elapsed() >= Duration::from_millis(400),
        "not held yet"
    );
    let waiting = tokio::spawn({
        let controller = controller.clone();
        async move { controller.reminders_handed(Duration::from_secs(20)).await }
    });
    pending(&mut handle, 1).await;
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("waited no longer than needed")
        .expect("ran");
    controller.sign_out().await;
    controller.shut_down().await;
}

/// A read as one member that ends after another member's workspace opened
/// says nothing of the first one's records.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_read_of_one_workspace_writes_nothing_in_the_next() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let clock = Arc::new(SlowClock::default());
    let reads = clock.clone();
    let service =
        ReminderService::with_plugins(Arc::new(move || reads.now()), vec![field_service()]);
    let on = ReminderSettings::default().turned(REMINDER, true);
    service.set_settings(on.clone());
    service.opened(engine);
    until("a notice is pending", || {
        service
            .notices()
            .is_some_and(|notices| !notices.pending.is_empty())
    })
    .await;
    clock.hold.store(2, Ordering::SeqCst);
    let slow = tokio::spawn({
        let service = service.clone();
        async move { service.refresh().await }
    });
    until("the slow read has read", || {
        clock.held.load(Ordering::SeqCst)
    })
    .await;
    // Another member, who also has reminders on and has no record.
    let (other, more_files) = replica.engine(
        &phone,
        ObjectCaller::new(
            replica.session.profile.workspace.id,
            Uuid::now_v7(),
            BTreeSet::new(),
            Vec::new(),
        ),
    );
    service.closed();
    service.set_settings(on);
    service.opened(other);
    clock.release();
    slow.await.expect("slow read");
    let after = service.notices();
    service.closed();
    service.drained().await;
    files.close_all().await;
    more_files.close_all().await;
    assert_eq!(after, Some(Notices::default()));
}

/// A page that was reloaded leaves its request for the next tap behind: the
/// next page's request takes over, and the tap is told to that page only.
#[tokio::test]
async fn a_newer_page_hears_the_tap_and_not_the_one_it_replaced() {
    let phone = Phone::new();
    replica(&phone, "http://127.0.0.1:1".into()).await;
    let controller = phone.launch();
    let mut handle = notices(&controller);
    controller.resume().await;
    let held = pending(&mut handle, 1).await.remove(0);
    let ask = || {
        let reminders = service(&controller);
        tokio::spawn(async move { reminders.next_open(Duration::from_secs(20)).await })
    };
    let abandoned = ask();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let current = ask();
    // Told at once, with nothing tapped.
    let replaced = tokio::time::timeout(Duration::from_secs(5), abandoned).await;
    assert!(matches!(replaced, Ok(Ok(None))), "{replaced:?}");
    handle.tapped(&held.id);
    assert_eq!(current.await.expect("ran").as_deref(), Some(VISIT));
    controller.sign_out().await;
    controller.shut_down().await;
}

/// Replaced while it was still reading what the tap was for: the tap is the
/// newer page's all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_replaced_while_it_reads_leaves_the_tap_to_the_newer_one() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let clock = Arc::new(SlowClock::default());
    let reads = clock.clone();
    let service =
        ReminderService::with_plugins(Arc::new(move || reads.now()), vec![field_service()]);
    service.set_settings(replica.session.reminders.clone());
    service.opened(engine);
    until("a notice is pending", || {
        service
            .notices()
            .is_some_and(|notices| !notices.pending.is_empty())
    })
    .await;
    let held = service.notices().expect("known").pending.remove(0);
    service.tapped(&held.id);
    // Its third look at the clock comes once the records are read.
    clock.hold.store(3, Ordering::SeqCst);
    let first = tokio::spawn({
        let service = service.clone();
        async move { service.next_open(Duration::from_secs(20)).await }
    });
    until("the first page's read is slow", || {
        clock.held.load(Ordering::SeqCst)
    })
    .await;
    let second = tokio::spawn({
        let service = service.clone();
        async move { service.next_open(Duration::from_secs(20)).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    clock.release();
    let answers = (first.await.expect("first"), second.await.expect("second"));
    service.closed();
    service.drained().await;
    files.close_all().await;
    assert_eq!(answers, (None, Some(VISIT.to_owned())));
}

/// The app reads the member's profile again as it starts, while the tap that
/// started it is being read: the tap is read again, not lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tap_outlives_a_profile_read_again_while_it_is_read() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let clock = Arc::new(SlowClock::default());
    let reads = clock.clone();
    let service =
        ReminderService::with_plugins(Arc::new(move || reads.now()), vec![field_service()]);
    service.set_settings(replica.session.reminders.clone());
    service.opened(engine.clone());
    until("a notice is pending", || {
        service
            .notices()
            .is_some_and(|notices| !notices.pending.is_empty())
    })
    .await;
    let held = service.notices().expect("known").pending.remove(0);
    service.tapped(&held.id);
    // Its third look at the clock comes once the records are read.
    clock.hold.store(3, Ordering::SeqCst);
    let page = tokio::spawn({
        let service = service.clone();
        async move { service.next_open(Duration::from_secs(5)).await }
    });
    until("the page's read is slow", || {
        clock.held.load(Ordering::SeqCst)
    })
    .await;
    service.opened(engine);
    clock.release();
    let answer = page.await.expect("ran");
    service.closed();
    service.drained().await;
    files.close_all().await;
    assert_eq!(answer.as_deref(), Some(VISIT));
}

/// A read that fails right after a cold open is tried again until the page's
/// request ends, and the tap is still there for its next one. A tap on a
/// notice that is not this session's is dropped all the same.
#[tokio::test]
async fn a_tap_outlives_a_read_that_failed_and_a_strangers_does_not() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let settings = replica.session.reminders.clone();
    let looks = Arc::new(AtomicUsize::new(0));
    let counted = looks.clone();
    let start = || {
        let counted = counted.clone();
        ReminderService::with_plugins(
            Arc::new(move || {
                counted.fetch_add(1, Ordering::SeqCst);
                Utc::now()
            }),
            vec![field_service()],
        )
    };
    let before = start();
    before.set_settings(settings.clone());
    before.opened(engine.clone());
    before.refresh().await;
    let held = before.notices().expect("known").pending.remove(0);
    before.detached();
    before.drained().await;

    let service = start();
    service.set_settings(settings.clone());
    files.suspend().await;
    service.opened(engine);
    service.tapped(&held.id);
    // Nothing can be read for the whole of the first request.
    assert_eq!(service.next_open(Duration::from_millis(700)).await, None);
    let page = tokio::spawn({
        let service = service.clone();
        async move { service.next_open(Duration::from_secs(5)).await }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    files.resume().await;
    let answer = page.await.expect("ran");

    // Another session's notice, with nothing to be read: gone at once.
    files.suspend().await;
    service.set_settings(ReminderSettings::default().turned(REMINDER, true));
    service.tapped(&held.id);
    let stranger = service.next_open(Duration::from_millis(300)).await;
    files.resume().await;
    service.set_settings(settings);
    let afterwards = service.next_open(Duration::from_millis(300)).await;
    // This session's, of words nobody declares: read once and gone.
    let (token, rest) = held.id.split_once('.').expect("token");
    let (_, at) = rest.split_once('.').expect("words");
    service.refresh().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    service.tapped(&format!("{token}.0000000000000000.{at}"));
    looks.store(0, Ordering::SeqCst);
    let unknown = service.next_open(Duration::from_millis(1500)).await;
    let looked = looks.load(Ordering::SeqCst);
    service.closed();
    service.drained().await;
    files.close_all().await;
    assert_eq!(answer.as_deref(), Some(VISIT));
    assert_eq!((stranger, afterwards, unknown), (None, None, None));
    assert!(looked <= 4, "read {looked} looks at the clock");
}

/// Signing in again is another session, even as the same member in the same
/// workspace; a new engine for the member who stays signed in is not.
#[tokio::test]
async fn the_same_member_signed_in_again_is_another_session() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    let service = ReminderService::with_plugins(Arc::new(Utc::now), vec![field_service()]);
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

/// Two declarations remind of records at one time with one notice. Once the
/// record whose words it carries goes, the phone is told to clear it: what
/// it shows would not be true of the other.
#[tokio::test]
async fn a_shared_notice_goes_with_the_record_whose_words_it_carries() {
    let phone = Phone::new();
    let replica = replica(&phone, "http://127.0.0.1:1".into()).await;
    let (engine, files) = replica.engine(&phone, replica.member());
    // A second declaration, for those on the way.
    let mut manifest = field_service();
    let mut travelling = manifest.reminders[0].clone();
    travelling.name = "on_the_way".into();
    travelling.when.values = vec!["on_the_way".into()];
    manifest.reminders[0].when.values = vec!["scheduled".into()];
    manifest.reminders.push(travelling);
    let other = format!("{PLUGIN}:on_the_way");
    let job = engine
        .create_record(
            JOB,
            &body(json!({"name": "Other job"})),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("job");
    engine
        .create_record(
            VISIT,
            &body(json!({
                "name": "Other",
                "platform.fieldservice:job": job.public_id,
                "platform.fieldservice:status": "on_the_way",
                START: replica.start.to_rfc3339(),
            })),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("visit");
    let clock = Arc::new(std::sync::Mutex::new(Utc::now()));
    let reads = clock.clone();
    let service = ReminderService::with_plugins(
        Arc::new(move || *reads.lock().expect("clock")),
        vec![manifest],
    );
    service.set_settings(
        ReminderSettings::default()
            .turned(REMINDER, true)
            .turned(&other, true),
    );
    service.opened(engine.clone());
    service.refresh().await;
    let written = service.notices().expect("known").pending;
    assert_eq!(written.len(), 1, "one for both");

    // Shown, with both records still ahead.
    *clock.lock().expect("clock") = replica.start - chrono::Duration::minutes(20);
    service.refresh().await;
    assert!(service
        .notices()
        .expect("known")
        .shown
        .contains(&written[0].id));
    engine
        .delete_record(
            VISIT,
            &replica.visit,
            replica.visit_version,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("deleted");
    service.refresh().await;
    let left = service.notices().expect("known");
    service.closed();
    service.drained().await;
    files.close_all().await;
    assert!(left.pending.is_empty());
    assert_eq!(left.shown.len(), 1, "the other record is still ahead");
    assert!(!left.shown.contains(&written[0].id));
}
