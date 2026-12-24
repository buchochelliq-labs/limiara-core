//! The reminders' routes (ADR 0054 §5) with a phone standing in for the
//! native half: off until the member turns one on and the phone lets the
//! app notify them, the phone handed a text, a time and an id and nothing
//! else, cleared when it is turned off even if the phone refuses the first
//! time, and a late answer to the phone's question undoing nothing.

use device_notices::{Allowed, NoticeList, NoticeState, NoticesError};
use device_shell::reminders::{
    self, NoticeCenter, Reminders, REMINDERS_OPENED_PATH, REMINDERS_PATH,
};
use device_shell::{Asset, Shell};
use http::Request;
use platform_device::app::{
    AppSettings, Browser, Controller, LoopbackRedirects, MemoryVault, Services,
};
use platform_device::MemoryKeys;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const PLUGIN: &str = "platform.fieldservice";
const REMINDER: &str = "platform.fieldservice:next_visit";
const VISIT: &str = "platform.fieldservice:visit";

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// A phone that records what it is handed and answers what it allows.
struct Phone {
    allows: Mutex<Allowed>,
    /// What the member answers when the phone asks them.
    answers: Mutex<Allowed>,
    asked: Mutex<usize>,
    /// While set, the phone's question stays on screen.
    on_screen: (Mutex<bool>, Condvar),
    /// How many of the next calls to `set` fail.
    failing: Mutex<usize>,
    handed: Mutex<Vec<NoticeList>>,
}

impl Phone {
    fn new(allows: Allowed, answers: Allowed) -> Arc<Self> {
        Arc::new(Self {
            allows: Mutex::new(allows),
            answers: Mutex::new(answers),
            asked: Mutex::new(0),
            on_screen: (Mutex::new(false), Condvar::new()),
            failing: Mutex::new(0),
            handed: Mutex::new(Vec::new()),
        })
    }

    fn last(&self) -> Option<NoticeList> {
        self.handed.lock().expect("handed").last().cloned()
    }

    fn asked(&self) -> usize {
        *self.asked.lock().expect("asked")
    }

    fn hold_question(&self, held: bool) {
        *self.on_screen.0.lock().expect("on screen") = held;
        self.on_screen.1.notify_all();
    }
}

impl NoticeCenter for Phone {
    fn set(&self, list: &NoticeList) -> Result<(), NoticesError> {
        let mut failing = self.failing.lock().expect("failing");
        if *failing > 0 {
            *failing -= 1;
            return Err(NoticesError::Platform("busy".into()));
        }
        self.handed.lock().expect("handed").push(list.clone());
        Ok(())
    }

    fn state(&self) -> Result<NoticeState, NoticesError> {
        Ok(NoticeState {
            notices: *self.allows.lock().expect("allows"),
        })
    }

    fn request(&self) -> Result<NoticeState, NoticesError> {
        *self.asked.lock().expect("asked") += 1;
        let mut held = self.on_screen.0.lock().expect("on screen");
        while *held {
            held = self.on_screen.1.wait(held).expect("wait");
        }
        let mut allows = self.allows.lock().expect("allows");
        if *allows == Allowed::NotAsked {
            *allows = *self.answers.lock().expect("answers");
        }
        Ok(NoticeState { notices: *allows })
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
            // As the app starts the plugin: its grant, then what to hold.
            let center: Arc<dyn NoticeCenter> = phone;
            tokio::spawn(reminders::follow(handle(&shell), center.clone()));
            shell.with_reminders(Reminders::new(center))
        }
        None => shell,
    }
}

fn handle(shell: &Shell) -> platform_device::reminders::ReminderHandle {
    device_shell::activity::declaration()
        .and_then(|declaration| shell.controller().grant(&declaration).notices())
        .expect("granted")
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

async fn put(shell: &Shell, body: Value) -> (u16, Value) {
    call(shell, "PUT", REMINDERS_PATH, Some(body)).await
}

/// Waits until what the phone was last handed passes `check`.
async fn handed(phone: &Phone, what: &str, check: impl Fn(&NoticeList) -> bool) -> NoticeList {
    for _ in 0..800 {
        if let Some(last) = phone.last().filter(|last| check(last)) {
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

/// A visit two hours from now, through the bridge; answers when it starts.
async fn visit(shell: &Shell, workspace: uuid::Uuid) -> i64 {
    let base = format!("/api/v1/workspaces/{workspace}/objects");
    let (status, job) = call(
        shell,
        "POST",
        &format!("{base}/platform.fieldservice:job/records"),
        Some(json!({"name": "Boiler job"})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let start = (chrono::Utc::now().timestamp() / 60 + 120) * 60;
    let (status, visit) = call(
        shell,
        "POST",
        &format!("{base}/{VISIT}/records"),
        Some(json!({
            "name": "Boiler",
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:scheduled_start":
                chrono::DateTime::from_timestamp(start, 0).expect("time").to_rfc3339(),
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    start
}

#[tokio::test]
async fn a_device_without_the_native_half_says_not_available() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path(), None);
    shell.controller().resume().await;
    let (status, state) = call(&shell, "GET", REMINDERS_PATH, None).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        state,
        json!({
            "available": false, "system": null, "language": null,
            "lead_minutes": 30, "lead_options": [10, 15, 30, 45, 60],
            "reminders": [],
        })
    );
    let (status, refused) = put(&shell, json!({"reminder": REMINDER, "enabled": true})).await;
    assert_eq!(
        (status, &refused["code"]),
        (503, &json!("reminders.unavailable"))
    );
    let (status, refused) = call(&shell, "GET", REMINDERS_OPENED_PATH, None).await;
    assert_eq!(
        (status, &refused["code"]),
        (503, &json!("reminders.unavailable"))
    );
    let (status, _) = call(&shell, "POST", REMINDERS_PATH, None).await;
    assert_eq!(status, 405);
    shell.controller().shut_down().await;
}

#[tokio::test]
async fn the_member_turns_it_on_and_the_phone_holds_the_notices_until_it_is_off() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Allowed::NotAsked, Allowed::OffInSystem);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;
    let on = json!({"reminder": REMINDER, "enabled": true});
    let (status, refused) = put(&shell, on.clone()).await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("reminders.no_workspace"))
    );
    assert_eq!(phone.asked(), 0);

    let workspace = open(&shell, "Tuga").await;
    let start = visit(&shell, workspace).await;
    let (status, state) = call(&shell, "GET", REMINDERS_PATH, None).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        state,
        json!({
            "available": true, "system": "not_asked", "language": null,
            "lead_minutes": 30, "lead_options": [10, 15, 30, 45, 60],
            "reminders": [{
                "id": REMINDER,
                "setting": "Remind me before my next job",
                "text": "Your next job starts in 30 minutes",
                "enabled": false,
            }],
        })
    );
    let (_, state) = call(
        &shell,
        "GET",
        &format!("{REMINDERS_PATH}?language=pt-PT"),
        None,
    )
    .await;
    assert_eq!(
        state["reminders"][0]["text"],
        "O seu próximo trabalho começa daqui a 30 minutos"
    );
    let (status, _) = call(&shell, "GET", &format!("{REMINDERS_PATH}?record=1"), None).await;
    assert_eq!(status, 400);

    for body in [
        json!({}),
        json!({"reminder": REMINDER}),
        json!({"enabled": true}),
        json!({"reminder": "a b", "enabled": true}),
        json!({"reminder": REMINDER, "enabled": true, "text": "Maria Silva"}),
        json!({"lead_minutes": 20}),
        json!({"lead_minutes": -10}),
        json!({"language": "../x"}),
    ] {
        let (status, refused) = put(&shell, body).await;
        assert_eq!(
            (status, &refused["code"]),
            (400, &json!("reminders.invalid"))
        );
    }
    // One the workspace does not have is refused before the phone asks.
    let (status, refused) = put(
        &shell,
        json!({"reminder": "platform.fieldservice:other", "enabled": true}),
    )
    .await;
    assert_eq!(
        (status, &refused["code"]),
        (404, &json!("reminders.not_offered"))
    );
    assert_eq!(phone.asked(), 0);

    // The member says no: it stays off, and the page can say why.
    let (status, refused) = put(&shell, on.clone()).await;
    assert_eq!(
        (status, &refused["code"]),
        (403, &json!("reminders.off_in_system"))
    );
    assert_eq!(phone.asked(), 1);
    assert!(shell.controller().reminder_settings().on.is_empty());

    // Allowed in the phone's settings: on, and the phone is handed the
    // text, the time and an id.
    *phone.allows.lock().expect("allows") = Allowed::Ready;
    let (status, state) = put(&shell, on).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        (&state["system"], &state["reminders"][0]["enabled"]),
        (&json!("ready"), &json!(true))
    );
    let list = handed(&phone, "a notice", |list| list.notices.len() == 1).await;
    let id = list.notices[0].id.clone();
    assert_eq!(
        serde_json::to_value(&list).expect("json"),
        json!({
            "notices": [{
                "id": id, "text": "Your next job starts in 30 minutes", "at": start - 1_800,
            }],
            "keep": [],
        })
    );
    // The lead time and the language: one change each, the switch as it is.
    let (status, state) = put(&shell, json!({"lead_minutes": 60, "language": "pt-PT"})).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(
        (&state["lead_minutes"], &state["language"]),
        (&json!(60), &json!("pt-PT"))
    );
    let list = handed(&phone, "the longer lead", |list| {
        list.notices
            .first()
            .is_some_and(|notice| notice.at == start - 3_600)
    })
    .await;
    assert_eq!(
        list.notices[0].text,
        "O seu próximo trabalho começa daqui a 60 minutos"
    );

    // A tap: the page is told which list to open.
    handle(&shell).tapped(&list.notices[0].id);
    let (status, opened) = call(&shell, "GET", REMINDERS_OPENED_PATH, None).await;
    assert_eq!((status, opened), (200, json!({"object": VISIT})));

    // Off: the phone refuses to clear the first time, and is asked again.
    *phone.failing.lock().expect("failing") = 1;
    let (status, state) = put(&shell, json!({"reminder": REMINDER, "enabled": false})).await;
    assert_eq!(status, 200, "{state}");
    assert_eq!(state["reminders"][0]["enabled"], false);
    handed(&phone, "nothing", |list| *list == NoticeList::default()).await;
    shell.controller().close_local().await;
    shell.controller().shut_down().await;
}

/// What the phone could not clear is handed to it again with nothing else
/// happening: a wipe is said once.
#[tokio::test]
async fn a_clear_the_phone_refused_is_handed_again() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Phone::new(Allowed::Ready, Allowed::Ready);
    let shell = shell(directory.path(), Some(phone.clone()));
    shell.controller().resume().await;
    let workspace = open(&shell, "Tuga").await;
    visit(&shell, workspace).await;
    let (status, _) = put(&shell, json!({"reminder": REMINDER, "enabled": true})).await;
    assert_eq!(status, 200);
    handed(&phone, "a notice", |list| list.notices.len() == 1).await;
    // Let what is still on its way arrive, then fail the clear alone.
    tokio::time::sleep(Duration::from_millis(700)).await;
    *phone.failing.lock().expect("failing") = 1;
    shell.controller().close_local().await;
    handed(&phone, "nothing", |list| *list == NoticeList::default()).await;
    assert_eq!(*phone.failing.lock().expect("failing"), 0);
    shell.controller().shut_down().await;
}

/// The phone's question waits on screen while the member turns the
/// reminder off, opens another workspace, or closes this one and opens it
/// again: their late yes turns nothing on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_answer_undoes_no_turn_off_and_reaches_no_other_session() {
    for meanwhile in ["turned off", "another workspace", "opened again"] {
        let directory = tempfile::tempdir().expect("dir");
        let phone = Phone::new(Allowed::NotAsked, Allowed::Ready);
        let shell = Arc::new(shell(directory.path(), Some(phone.clone())));
        shell.controller().resume().await;
        let first = open(&shell, "First").await;
        phone.hold_question(true);
        let asking = tokio::spawn({
            let shell = shell.clone();
            async move { put(&shell, json!({"reminder": REMINDER, "enabled": true})).await }
        });
        let mut on_screen = false;
        for _ in 0..400 {
            on_screen = phone.asked() == 1;
            if on_screen {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let ran = match meanwhile {
            "another workspace" => {
                shell.controller().close_local().await;
                open(&shell, "Second").await;
                true
            }
            // The same workspace and member, but not the same session.
            "opened again" => {
                shell.controller().close_local().await;
                shell.controller().open_local(first).await.is_ok()
            }
            _ => {
                put(&shell, json!({"reminder": REMINDER, "enabled": false}))
                    .await
                    .0
                    == 200
            }
        };
        // Released before anything is asserted: a failed test must not
        // leave a thread waiting.
        phone.hold_question(false);
        let (status, refused) = asking.await.expect("ran");
        assert!(on_screen, "the phone asked");
        assert!(ran, "{meanwhile}");
        let code = if meanwhile == "turned off" {
            "reminders.changed"
        } else {
            "reminders.no_workspace"
        };
        assert_eq!(
            (status, &refused["code"]),
            (409, &json!(code)),
            "{meanwhile}"
        );
        assert!(shell.controller().reminder_settings().on.is_empty());
        shell.controller().close_local().await;
        shell.controller().shut_down().await;
    }
}
