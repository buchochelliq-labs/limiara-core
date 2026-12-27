//! The activity's routes (ADR 0054) with a phone standing in for the
//! native half: off until the member turns it on, refused while the
//! phone's own settings turn the app's activities off, the phone handed a
//! label, a start and a token from Start to Done and nothing once it is
//! off, and a device without the native half says "not available".

use device_shell::activity::{self, Activities, LockScreen};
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

const ACTIVITY: &str = "platform.fieldservice:visit_in_progress";
const VISIT: &str = "platform.fieldservice:visit";

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// A phone that records what it is handed and answers what it allows.
struct Phone {
    allows: Mutex<device_notices::Activities>,
    /// How many of the next calls to `show` fail.
    failing: Mutex<usize>,
    handed: Mutex<Vec<device_notices::Show>>,
}

impl Phone {
    fn new(allows: device_notices::Activities) -> Arc<Self> {
        Arc::new(Self {
            allows: Mutex::new(allows),
            failing: Mutex::new(0),
            handed: Mutex::new(Vec::new()),
        })
    }

    fn last(&self) -> Option<device_notices::Show> {
        self.handed.lock().expect("handed").last().cloned()
    }
}

impl LockScreen for Phone {
    fn show(
        &self,
        show: &device_notices::Show,
    ) -> Result<device_notices::Outcome, device_notices::NoticesError> {
        let mut failing = self.failing.lock().expect("failing");
        if *failing > 0 {
            *failing -= 1;
            return Err(device_notices::NoticesError::Platform("busy".into()));
        }
        self.handed.lock().expect("handed").push(show.clone());
        Ok(device_notices::Outcome {
            showing: show.activity.is_some(),
        })
    }

    fn state(&self) -> Result<device_notices::State, device_notices::NoticesError> {
        Ok(device_notices::State {
            activities: *self.allows.lock().expect("allows"),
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
    let assets = HashMap::from([(
        "/index.html".to_owned(),
        Asset {
            bytes: b"<div id=\"root\"></div>".to_vec(),
            mime_type: "text/html".into(),
        },
    )]);
    let shell = Shell::new(
        controller(directory),
        Arc::new(assets),
        directory.join("demonstration"),
    );
    match phone {
        Some(phone) => {
            // As the app starts the plugin: its grant, then what to show.
            let handle = activity::declaration()
                .and_then(|declaration| shell.controller().grant(&declaration).activity())
                .expect("granted");
            let screen: Arc<dyn LockScreen> = phone;
            tokio::spawn(activity::follow(handle.clone(), screen.clone()));
            shell.with_activity(Activities::new(screen, handle))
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

/// What the phone was last handed, once it is an activity (or nothing).
async fn handed(phone: &Phone, activity: bool) -> device_notices::Show {
    for _ in 0..600 {
        if let Some(last) = phone
            .last()
            .filter(|last| last.activity.is_some() == activity)
        {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "the phone was never handed {}: {:?}",
        if activity { "an activity" } else { "nothing" },
        phone.last()
    );
}

/// A visit of now, through the bridge.
async fn visit(shell: &Shell, workspace: uuid::Uuid) -> Value {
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
            "platform.fieldservice:address": {
                "line1": "Rua das Flores 12", "locality": "Lisboa", "country": "PT",
            },
            "platform.fieldservice:scheduled_start": chrono::Utc::now().to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    visit
}

async fn tap(shell: &Shell, workspace: uuid::Uuid, visit: &Value, action: &str) -> Value {
    let path = format!(
        "/api/v1/workspaces/{workspace}/objects/{VISIT}/records/{}",
        visit["id"].as_str().expect("id")
    );
    let (_, current) = call(shell, "GET", &path, None).await;
    let values = if action == "done" {
        json!({"platform.fieldservice:completion_notes": "Replaced the valve"})
    } else {
        json!({})
    };
    let (status, after) = call(
        shell,
        "POST",
        &format!("{path}/quick-actions/{action}"),
        Some(json!({"expected_version": current["version"], "values": values})),
    )
    .await;
    assert_eq!(status, 200, "{after}");
    after
}

#[tokio::test]
async fn a_device_without_the_native_half_says_not_available() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path(), None);
    shell.controller().resume().await;
    let (status, state) = call(&shell, "GET", activity::ACTIVITY_PATH, None).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        state,
        json!({
            "available": false, "system": null, "language": null,
            "activities": [], "showing": false,
        })
    );
    let (status, refused) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(json!({"activity": ACTIVITY, "enabled": true})),
    )
    .await;
    assert_eq!(status, 503, "{refused}");
    assert_eq!(refused["code"], "activity.unavailable");
    let (status, refused) = call(&shell, "GET", activity::ACTIVITY_OPENED_PATH, None).await;
    assert_eq!(status, 503, "{refused}");
    assert_eq!(refused["code"], "activity.unavailable");
    // A record's page still learns what the workspace declares, so it can
    // show the same time; nothing was turned on behind it.
    let local = shell
        .controller()
        .create_local_with("Tuga", "Ada", &["platform.fieldservice".to_owned()])
        .await
        .expect("created");
    let (_, state) = call(&shell, "GET", activity::ACTIVITY_PATH, None).await;
    assert_eq!(state["available"], false);
    assert_eq!(state["activities"][0]["id"], ACTIVITY, "{state}");
    assert_eq!(state["activities"][0]["object"], VISIT);
    assert_eq!(state["activities"][0]["enabled"], false);
    assert!(shell.controller().activity_settings().on.is_empty());
    let _ = local;
    shell.controller().close_local().await;
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn the_member_turns_it_on_and_the_phone_shows_the_visit_from_start_to_done() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(device_notices::Activities::OffInSystem);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;

    // No workspace: nothing to turn on.
    let turn_on = json!({"activity": ACTIVITY, "enabled": true});
    let (status, refused) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(turn_on.clone()),
    )
    .await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "activity.no_workspace");

    let local = shell
        .controller()
        .create_local_with("Tuga", "Ada", &["platform.fieldservice".to_owned()])
        .await
        .expect("created");
    // Off until the member turns it on.
    let (status, state) = call(&shell, "GET", activity::ACTIVITY_PATH, None).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        state,
        json!({
            "available": true,
            "system": "off_in_system",
            "language": null,
            "showing": false,
            "activities": [{
                "id": ACTIVITY,
                "setting": "Show on the lock screen the visit you are on the way to or working on",
                "label": "Visit in progress",
                "enabled": false,
                "object": VISIT,
                "when_field": "platform.fieldservice:status",
                "when_values": ["in_progress"],
                "since_field": "platform.fieldservice:started_at",
                "earlier": {
                    "label": "On the way",
                    "when_values": ["on_the_way"],
                    "since_field": "platform.fieldservice:set_off_at",
                    "arrival": true,
                },
            }],
        })
    );

    // The page asks for its own language's words; anything else in the
    // query is refused.
    let (status, state) = call(
        &shell,
        "GET",
        &format!("{}?language=pt-PT", activity::ACTIVITY_PATH),
        None,
    )
    .await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(state["activities"][0]["label"], "Visita em curso");
    assert_eq!(state["language"], Value::Null);
    for query in ["language=../x", "record=1", "language=pt-PT&record=1"] {
        let (status, refused) = call(
            &shell,
            "GET",
            &format!("{}?{query}", activity::ACTIVITY_PATH),
            None,
        )
        .await;
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["code"], "activity.invalid");
    }

    // The phone's own settings turn the app's activities off: it stays
    // off, and the page can say why.
    let (status, refused) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(turn_on.clone()),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "activity.off_in_system");
    assert!(shell.controller().activity_settings().on.is_empty());

    // Anything but the three fields is refused, and so is a declaration
    // the workspace does not have.
    for body in [
        json!({"activity": ACTIVITY, "enabled": true, "label": "Maria Silva"}),
        json!({"activity": ACTIVITY}),
        json!({"enabled": true}),
        json!({"activity": "a b", "enabled": true}),
        json!({"language": "../x"}),
    ] {
        let (status, refused) = call(&shell, "PUT", activity::ACTIVITY_PATH, Some(body)).await;
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["code"], "activity.invalid");
    }
    *phone.allows.lock().expect("allows") = device_notices::Activities::Ready;
    let (status, refused) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(json!({"activity": "platform.fieldservice:other", "enabled": true})),
    )
    .await;
    assert_eq!(status, 404, "{refused}");
    assert_eq!(refused["code"], "activity.not_offered");

    // An OS without activities: not available.
    *phone.allows.lock().expect("allows") = device_notices::Activities::Unavailable;
    let (_, state) = call(&shell, "GET", activity::ACTIVITY_PATH, None).await;
    assert_eq!(
        (&state["available"], &state["system"]),
        (&json!(false), &Value::Null)
    );
    let (status, refused) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(turn_on.clone()),
    )
    .await;
    assert_eq!(status, 503, "{refused}");
    assert_eq!(refused["code"], "activity.unavailable");

    // Allowed: on, in the member's language.
    *phone.allows.lock().expect("allows") = device_notices::Activities::Ready;
    let (status, state) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(json!({"activity": ACTIVITY, "enabled": true, "language": "pt-PT"})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(state["system"], "ready");
    assert_eq!(state["language"], "pt-PT");
    assert_eq!(state["activities"][0]["enabled"], true);
    assert_eq!(
        state["activities"][0]["setting"],
        "Mostrar no ecrã bloqueado a visita para onde vai ou em que está a trabalhar"
    );
    assert_eq!(state["showing"], false);
    // Nothing in progress: the phone is told to show nothing.
    assert_eq!(handed(&phone, false).await.activity, None);

    // Start, through the bridge: the shell's own write hook has the phone
    // handed the label, the start and a token. The first call fails, and
    // is made again.
    let boiler = visit(&shell, local.id).await;
    *phone.failing.lock().expect("failing") = 1;
    let started = tap(&shell, local.id, &boiler, "start").await;
    let show = handed(&phone, true).await;
    let shown = show.activity.clone().expect("activity");
    assert_eq!(shown.label, "Visita em curso");
    assert_eq!(
        shown.since,
        chrono::DateTime::parse_from_rfc3339(
            started["platform.fieldservice:started_at"]
                .as_str()
                .expect("started")
        )
        .expect("time")
        .timestamp()
    );
    assert_eq!(
        serde_json::to_value(&show).expect("json"),
        json!({"activity": {"label": "Visita em curso", "since": shown.since, "arrival": null, "staleAt": null, "token": shown.token}})
    );
    let text = serde_json::to_string(&show).expect("json");
    for private in [
        "Boiler",
        "Rua das Flores",
        boiler["id"].as_str().expect("id"),
        &local.id.to_string(),
    ] {
        assert!(!text.contains(private), "{text}");
    }
    let (_, state) = call(&shell, "GET", activity::ACTIVITY_PATH, None).await;
    assert_eq!(state["showing"], true);

    // A tap on it: the page is told which list to open, once.
    shell.activity_tapped();
    let (status, opened) = call(&shell, "GET", activity::ACTIVITY_OPENED_PATH, None).await;
    assert_eq!((status, &opened), (200, &json!({"object": VISIT})));

    // Done: nothing is shown.
    tap(&shell, local.id, &boiler, "done").await;
    assert_eq!(handed(&phone, false).await.activity, None);

    // Started again and turned off: nothing is shown.
    let radiator = visit(&shell, local.id).await;
    tap(&shell, local.id, &radiator, "start").await;
    handed(&phone, true).await;
    let (status, state) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(json!({"activity": ACTIVITY, "enabled": false})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        (&state["activities"][0]["enabled"], &state["showing"]),
        (&json!(false), &json!(false))
    );
    assert_eq!(handed(&phone, false).await.activity, None);
    shell.controller().close_local().await;
    shell.controller().shut_down().await;
}

/// Messages, as the phone opens it: what the lock screen had been handed
/// by then is kept, since the phone starts nothing once Messages is open.
struct Messages {
    phone: Arc<Phone>,
    seen: Mutex<Vec<Option<device_notices::Show>>>,
}

impl device_shell::message_open::MessageOpener for Messages {
    fn open(&self, _link: &device_shell::message_open::MessageLink) -> Result<bool, String> {
        self.seen.lock().expect("seen").push(self.phone.last());
        Ok(true)
    }
}

/// On my way saves, then opens Messages at once (ADR 0041 §9): the phone
/// is handed "On the way" before the app goes behind Messages, and
/// Messages opens all the same when the phone refuses the activity.
#[tokio::test]
async fn on_my_way_is_on_the_lock_screen_before_messages_opens() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(device_notices::Activities::Ready);
    let messages = Arc::new(Messages {
        phone: phone.clone(),
        seen: Mutex::new(Vec::new()),
    });
    let shell = shell(directory.path(), Some(phone.clone())).with_message_open(
        device_shell::message_open::MessageOpens::new(Some(
            messages.clone() as Arc<dyn device_shell::message_open::MessageOpener>
        )),
    );
    shell.controller().resume().await;
    let local = shell
        .controller()
        .create_local_with("Tuga", "Ada", &["platform.fieldservice".to_owned()])
        .await
        .expect("created");
    let (status, state) = call(
        &shell,
        "PUT",
        activity::ACTIVITY_PATH,
        Some(json!({"activity": ACTIVITY, "enabled": true})),
    )
    .await;
    assert_eq!(status, 200, "{state}");
    let message = json!({"to": "+351912345678", "body": "I am on my way."});

    let boiler = visit(&shell, local.id).await;
    tap(&shell, local.id, &boiler, "on_my_way").await;
    let (status, opened) = call(&shell, "POST", "/api/device/message", Some(message.clone())).await;
    assert_eq!((status, &opened["opened"]), (200, &json!(true)));
    let seen = messages.seen.lock().expect("seen")[0].clone();
    let shown = seen
        .and_then(|show| show.activity)
        .expect("handed before Messages opened");
    assert_eq!(shown.label, "On the way");

    // The phone refuses every activity: Messages opens all the same.
    tap(&shell, local.id, &boiler, "start").await;
    *phone.failing.lock().expect("failing") = usize::MAX;
    let (status, opened) = call(&shell, "POST", "/api/device/message", Some(message)).await;
    assert_eq!((status, &opened["opened"]), (200, &json!(true)));
    assert_eq!(messages.seen.lock().expect("seen").len(), 2);
    shell.controller().close_local().await;
    shell.controller().shut_down().await;
}
