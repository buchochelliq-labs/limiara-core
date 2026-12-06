//! Local workspaces through the `limiara://` scheme, as the sign-in screen
//! and the app's bar reach them: listed, created, opened, closed and
//! deleted, every delete only after the phone's owner check passes.

use async_trait::async_trait;
use device_shell::local::{OwnerCheck, OwnerVerdict};
use device_shell::{Asset, Shell};
use http::{Request, Response};
use platform_device::app::{
    AppSettings, Browser, Controller, LoopbackRedirects, MemoryLocalKeys, MemoryLocalWorkspaces,
    MemoryVault, Services,
};
use platform_device::MemoryKeys;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// An owner check that answers as told and counts what it was asked.
struct Scripted {
    verdict: Mutex<OwnerVerdict>,
    asked: Mutex<Vec<String>>,
}

impl Scripted {
    fn new(verdict: OwnerVerdict) -> Arc<Self> {
        Arc::new(Self {
            verdict: Mutex::new(verdict),
            asked: Mutex::new(Vec::new()),
        })
    }

    fn answer(&self, verdict: OwnerVerdict) {
        *self.verdict.lock().expect("verdict") = verdict;
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }
}

#[async_trait]
impl OwnerCheck for Scripted {
    async fn available(&self) -> bool {
        !matches!(
            *self.verdict.lock().expect("verdict"),
            OwnerVerdict::Unavailable(_)
        )
    }

    async fn verify(&self, reason: &str) -> OwnerVerdict {
        self.asked.lock().expect("asked").push(reason.to_owned());
        self.verdict.lock().expect("verdict").clone()
    }
}

fn shell(directory: &std::path::Path) -> Shell {
    let assets: HashMap<String, Asset> = HashMap::new();
    let controller = Controller::new(
        directory.join("workspaces"),
        AppSettings {
            redirect_uri: "http://127.0.0.1:47185/callback".into(),
            device_name: "Test".into(),
            platform: "ios".into(),
        },
        Services {
            vault: Arc::new(MemoryVault::default()),
            keys: Arc::new(MemoryKeys::new()),
            local_workspaces: Arc::new(MemoryLocalWorkspaces::default()),
            local_keys: Arc::new(MemoryLocalKeys::default()),
            backup_keys: Arc::new(platform_device::backup::MemoryBackupKeys::default()),
            browser: Arc::new(NoBrowser),
            redirects: Arc::new(
                LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
            ),
        },
    );
    Shell::new(
        controller,
        Arc::new(assets),
        directory.join("demonstration"),
    )
}

async fn send(shell: &Shell, method: &str, path: &str, body: Option<Value>) -> Response<Vec<u8>> {
    let mut request = Request::builder()
        .method(method)
        .uri(format!("limiara://localhost{path}"));
    let bytes = match body {
        Some(body) => {
            request = request.header("content-type", "application/json");
            serde_json::to_vec(&body).expect("body")
        }
        None => Vec::new(),
    };
    shell.respond(request.body(bytes).expect("request")).await
}

fn json_body(response: &Response<Vec<u8>>) -> Value {
    serde_json::from_slice(response.body()).expect("JSON body")
}

async fn create(shell: &Shell, name: &str) -> String {
    let created = send(
        shell,
        "POST",
        "/api/device/local",
        Some(json!({"name": name, "owner_name": "Ada Lovelace"})),
    )
    .await;
    assert_eq!(created.status(), 200, "{}", json_body(&created));
    assert_eq!(created.headers()["cache-control"], "no-store");
    assert!(created.headers().contains_key("content-security-policy"));
    let status = json_body(&created);
    assert_eq!(status["phase"], "local");
    assert_eq!(status["workspace"], name);
    let list = json_body(&send(shell, "GET", "/api/device/local", None).await);
    list["workspaces"]
        .as_array()
        .and_then(|workspaces| workspaces.iter().find(|local| local["name"] == name))
        .and_then(|local| local["id"].as_str())
        .expect("listed")
        .to_owned()
}

#[tokio::test]
async fn local_workspaces_are_created_opened_and_closed_through_the_scheme() {
    let directory = tempfile::tempdir().expect("dir");
    let changes = Arc::new(AtomicUsize::new(0));
    let counted = changes.clone();
    let shell = shell(directory.path()).on_local_change(Arc::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
    }));

    let empty = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(empty["workspaces"], json!([]));
    assert_eq!(empty["can_delete"], false, "no owner check by default");
    assert_eq!(empty["unavailable"], Value::Null);

    let id = create(&shell, "Notebook").await;
    assert_eq!(changes.load(Ordering::SeqCst), 1);
    // The bridge answers over it, as a local workspace.
    let workspaces = json_body(&send(&shell, "GET", "/api/v1/workspaces", None).await);
    assert_eq!(workspaces["data"][0]["mode"], "local");

    // A second one cannot open beside it.
    let busy = send(&shell, "POST", &format!("/api/device/local/{id}"), None).await;
    assert_eq!(busy.status(), 409);
    assert_eq!(json_body(&busy)["code"], "local.busy");

    // Closing is the session's sign-out; reopening is a POST.
    let closed = json_body(&send(&shell, "DELETE", "/api/device/session", None).await);
    assert_eq!(closed["phase"], "signed_out");
    let reopened = send(&shell, "POST", &format!("/api/device/local/{id}"), None).await;
    assert_eq!(reopened.status(), 200);
    assert_eq!(json_body(&reopened)["phase"], "local");

    // Names are checked; the detail says what to fix.
    send(&shell, "DELETE", "/api/device/session", None).await;
    let invalid = send(
        &shell,
        "POST",
        "/api/device/local",
        Some(json!({"name": "  ", "owner_name": "Ada"})),
    )
    .await;
    assert_eq!(invalid.status(), 400);
    assert_eq!(json_body(&invalid)["code"], "local.name_invalid");

    // Unknown ids and paths.
    let missing = send(
        &shell,
        "POST",
        &format!("/api/device/local/{}", uuid::Uuid::now_v7()),
        None,
    )
    .await;
    assert_eq!(missing.status(), 404);
    assert_eq!(json_body(&missing)["code"], "local.not_found");
    let nonsense = send(&shell, "POST", "/api/device/local/not-an-id", None).await;
    assert_eq!(nonsense.status(), 404);
}

#[tokio::test]
async fn a_delete_happens_only_after_the_owner_check_passes() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Declined);
    let shell = shell(directory.path()).with_owner_check(owner.clone());
    let id = create(&shell, "Notebook").await;
    let path = format!("/api/device/local/{id}");

    // Declined: the workspace stays, and stays open.
    let declined = send(&shell, "DELETE", &path, None).await;
    assert_eq!(declined.status(), 403);
    assert_eq!(json_body(&declined)["code"], "device.owner_check_declined");
    assert_eq!(owner.asked().len(), 1);
    // The workspace's name ends the prompt, so it cannot reword it.
    assert!(
        owner.asked()[0].ends_with(": Notebook"),
        "{:?}",
        owner.asked()
    );
    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["workspaces"].as_array().map(Vec::len), Some(1));
    assert_eq!(list["can_delete"], true);
    let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(status["phase"], "local");

    // No owner check on the device: refused, never allowed.
    owner.answer(OwnerVerdict::Unavailable("no passcode".into()));
    let unavailable = send(&shell, "DELETE", &path, None).await;
    assert_eq!(unavailable.status(), 403);
    assert_eq!(
        json_body(&unavailable)["code"],
        "device.owner_check_unavailable"
    );
    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["workspaces"].as_array().map(Vec::len), Some(1));
    assert_eq!(list["can_delete"], false);

    // Passed: deleted, and closed first.
    owner.answer(OwnerVerdict::Passed);
    let deleted = send(&shell, "DELETE", &path, None).await;
    assert_eq!(deleted.status(), 200, "{}", json_body(&deleted));
    assert_eq!(json_body(&deleted)["phase"], "signed_out");
    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["workspaces"], json!([]));
    assert_eq!(owner.asked().len(), 3);

    // Gone: nothing to ask about.
    let again = send(&shell, "DELETE", &path, None).await;
    assert_eq!(again.status(), 404);
    assert_eq!(owner.asked().len(), 3);
}

#[tokio::test]
async fn without_an_owner_check_nothing_is_deleted() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    let id = create(&shell, "Notebook").await;
    let refused = send(&shell, "DELETE", &format!("/api/device/local/{id}"), None).await;
    assert_eq!(refused.status(), 403);
    assert_eq!(
        json_body(&refused)["code"],
        "device.owner_check_unavailable"
    );
    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["workspaces"].as_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn unprotected_local_workspaces_are_listed_but_not_opened() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Passed);
    let shell = shell(directory.path()).with_owner_check(owner.clone());
    let id = create(&shell, "Notebook").await;
    send(&shell, "DELETE", "/api/device/session", None).await;
    shell.local_unavailable("this phone could not protect them");

    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["unavailable"], "this phone could not protect them");
    assert_eq!(list["workspaces"].as_array().map(Vec::len), Some(1));
    for (method, path, body) in [
        (
            "POST",
            "/api/device/local".to_owned(),
            Some(json!({"name": "Another", "owner_name": "Ada"})),
        ),
        ("POST", format!("/api/device/local/{id}"), None),
        ("DELETE", format!("/api/device/local/{id}"), None),
    ] {
        let refused = send(&shell, method, &path, body).await;
        assert_eq!(refused.status(), 503, "{method} {path}");
        assert_eq!(json_body(&refused)["code"], "device.local_unavailable");
    }
    assert!(owner.asked().is_empty());
}

#[tokio::test]
async fn the_sign_in_screen_suggests_the_address_from_settings() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert!(status.get("suggested_address").is_none());
    shell.suggest_address(Some("  https://limiara.example/workspaces/1  "));
    let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(
        status["suggested_address"],
        "https://limiara.example/workspaces/1"
    );
    shell.suggest_address(Some("   "));
    let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert!(status.get("suggested_address").is_none());
}

#[tokio::test]
async fn the_settings_for_local_workspaces_reach_the_app() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    // The reminder is on until the member turns it off; no name is offered.
    assert_eq!(status["remind_no_backup"], true);
    assert!(status.get("default_owner_name").is_none());

    shell.remind_no_backup(false);
    shell.default_owner_name(Some("  Ada Lovelace "));
    let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(status["remind_no_backup"], false);
    assert_eq!(status["default_owner_name"], "Ada Lovelace");

    // A name a new workspace would refuse is not offered.
    for refused in ["   ", "Ada\u{202E}ecalevoL", &"A".repeat(81)] {
        shell.default_owner_name(Some(refused));
        let status = json_body(&send(&shell, "GET", "/api/device/session", None).await);
        assert!(status.get("default_owner_name").is_none(), "{refused:?}");
    }
}

/// Creating, opening and closing a local workspace answer the same status
/// as the session route, preferences included: the app replaces its status
/// with the answer, so a reminder the member turned off stays off.
#[tokio::test]
async fn local_actions_answer_the_member_preferences() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    shell.remind_no_backup(false);
    shell.default_owner_name(Some("Ada Lovelace"));
    let created = send(
        &shell,
        "POST",
        "/api/device/local",
        Some(json!({"name": "Notes", "owner_name": "Ada Lovelace"})),
    )
    .await;
    let status = json_body(&created);
    assert_eq!(status["phase"], "local");
    assert_eq!(status["remind_no_backup"], false, "{status}");
    assert_eq!(status["default_owner_name"], "Ada Lovelace");
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(status, session);
}

#[test]
fn the_storage_figure_counts_every_file_under_the_workspaces() {
    let directory = tempfile::tempdir().expect("dir");
    assert_eq!(device_shell::storage_used(directory.path()), 0);
    std::fs::write(directory.path().join("a.sqlite"), [0u8; 1000]).expect("write");
    std::fs::create_dir_all(directory.path().join("local")).expect("dir");
    std::fs::write(
        directory.path().join("local").join("b.sqlite-wal"),
        [0u8; 24],
    )
    .expect("write");
    assert_eq!(device_shell::storage_used(directory.path()), 1024);
    assert_eq!(
        device_shell::storage_used(&directory.path().join("missing")),
        0
    );
}

/// The storage figure is computed off the caller's thread, one walk at a
/// time, and a burst of changes costs one more walk, not one each.
#[test]
fn slow_reports_run_aside_and_fold_bursts_together() {
    use std::time::{Duration, Instant};
    let runs = Arc::new(AtomicUsize::new(0));
    let busy = Arc::new(AtomicUsize::new(0));
    let (counted, overlap) = (runs.clone(), busy.clone());
    let report = device_shell::Coalesced::new(move || {
        assert_eq!(
            overlap.fetch_add(1, Ordering::SeqCst),
            0,
            "two walks at once"
        );
        std::thread::sleep(Duration::from_millis(150));
        overlap.fetch_sub(1, Ordering::SeqCst);
        counted.fetch_add(1, Ordering::SeqCst);
    });
    let started = Instant::now();
    report.ask();
    std::thread::sleep(Duration::from_millis(30));
    for _ in 0..20 {
        report.ask();
    }
    assert!(
        started.elapsed() < Duration::from_millis(120),
        "asking waited"
    );
    let settled = |expected: usize| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while runs.load(Ordering::SeqCst) < expected {
            assert!(Instant::now() < deadline, "never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(runs.load(Ordering::SeqCst), expected);
    };
    // The first walk, then one for the twenty asked during it.
    settled(2);
    report.ask();
    settled(3);
}

/// The marks the shell and the controller give, for the battery reports.
#[derive(Default)]
struct Marks(Mutex<Vec<(bool, &'static str)>>);

impl platform_device::marks::ActionMarks for Marks {
    fn begin(&self, action: platform_device::marks::Action) -> u64 {
        self.0.lock().expect("marks").push((true, action.name()));
        1
    }

    fn end(&self, action: platform_device::marks::Action, _mark: u64) {
        self.0.lock().expect("marks").push((false, action.name()));
    }
}

#[tokio::test]
async fn requests_are_marked_by_kind_and_the_reports_route_answers() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    let marks = Arc::new(Marks::default());
    shell.controller().set_marks(marks.clone());
    let id = create(&shell, "My notebook").await;
    let prefix = format!("/api/v1/workspaces/{id}");
    let listed = send(&shell, "GET", &format!("{prefix}/objects"), None).await;
    assert_eq!(listed.status(), 200);
    send(&shell, "GET", &format!("{prefix}/search?q=Lovelace"), None).await;
    let begun: Vec<&str> = marks
        .0
        .lock()
        .expect("marks")
        .iter()
        .filter(|(begin, _)| *begin)
        .map(|(_, name)| *name)
        .collect();
    assert_eq!(begun, vec!["local_create", "other_read", "search"]);

    // Off the phone there are no reports, and the route says so.
    let reports = send(&shell, "GET", "/api/device/energy", None).await;
    assert_eq!(reports.status(), 200);
    assert_eq!(reports.headers()["cache-control"], "no-store");
    let body = json_body(&reports);
    assert_eq!(body["available"], false);
    assert_eq!(body["reports"], json!([]));
}

/// The platform's code for why protection failed reaches the screen, so a
/// member can report it; anything else in its answer does not.
#[test]
fn the_platforms_protection_code_is_shown_and_nothing_else() {
    use device_shell::local::unprotected_reason;
    assert_eq!(
        unprotected_reason("not_applied:folder=unreported,file=after_first_unlock"),
        "this phone could not protect them (not_applied:folder=unreported,file=after_first_unlock); try again after unlocking it"
    );
    // A path or a sentence from the system is reduced to the code's
    // characters, and kept short.
    let reason = unprotected_reason("set_failed /var/mobile/Containers/Data/x \"<b>\"");
    assert!(!reason.contains('/'), "{reason}");
    assert!(
        reason.contains("(set_failedvarmobileContainersDatax"),
        "{reason}"
    );
    assert!(!reason.contains('<'), "{reason}");
    let long = unprotected_reason(&"a".repeat(500));
    assert!(long.len() < 200, "{long}");
    assert_eq!(
        unprotected_reason(""),
        "this phone could not protect them; try again after unlocking it"
    );
}

#[tokio::test]
async fn plugins_are_chosen_at_creation_and_changed_while_open() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());

    // Nothing is open yet: what a new workspace can start with, and no
    // change.
    let carried = send(&shell, "GET", "/api/device/local/plugins", None).await;
    assert_eq!(carried.status(), 200);
    let carried = json_body(&carried);
    assert_eq!(carried["open"], false);
    assert_eq!(carried["plugins"].as_array().map(Vec::len), Some(3));
    assert!(carried["plugins"][0]["name"].is_string());
    let closed = send(
        &shell,
        "PUT",
        "/api/device/local/plugins",
        Some(json!({"enabled": {"platform.sales": true}})),
    )
    .await;
    assert_eq!(closed.status(), 409);
    assert_eq!(json_body(&closed)["code"], "local.not_open");

    let created = send(
        &shell,
        "POST",
        "/api/device/local",
        Some(json!({"name": "Tuga", "owner_name": "Ada", "plugins": ["platform.sales"]})),
    )
    .await;
    assert_eq!(created.status(), 200, "{}", json_body(&created));
    let enabled = |listed: &Value, id: &str| {
        listed["plugins"]
            .as_array()
            .and_then(|plugins| plugins.iter().find(|plugin| plugin["id"] == id))
            .map(|plugin| plugin["enabled"].clone())
    };
    let listed = json_body(&send(&shell, "GET", "/api/device/local/plugins", None).await);
    assert_eq!(listed["open"], true);
    assert_eq!(enabled(&listed, "platform.sales"), Some(json!(true)));
    assert_eq!(enabled(&listed, "platform.activities"), Some(json!(false)));

    let changed = send(
        &shell,
        "PUT",
        "/api/device/local/plugins",
        Some(json!({"enabled": {"platform.activities": true, "platform.sales": false}})),
    )
    .await;
    assert_eq!(changed.status(), 200, "{}", json_body(&changed));
    let changed = json_body(&changed);
    assert_eq!(enabled(&changed, "platform.sales"), Some(json!(false)));
    assert_eq!(enabled(&changed, "platform.activities"), Some(json!(true)));

    // Only the plugins the app carries, named as strings and booleans.
    for body in [
        json!({"enabled": {"example.elsewhere": true}}),
        json!({"enabled": {"platform.sales": "yes"}}),
        json!({"enabled": ["platform.sales"]}),
    ] {
        let refused = send(&shell, "PUT", "/api/device/local/plugins", Some(body)).await;
        assert_eq!(refused.status(), 400);
        assert_eq!(json_body(&refused)["code"], "local.plugin_unknown");
    }
    let wrong = send(&shell, "DELETE", "/api/device/local/plugins", None).await;
    assert_eq!(wrong.status(), 405);

    // A workspace is not made with a plugin the app does not carry.
    send(&shell, "DELETE", "/api/device/session", None).await;
    let refused = send(
        &shell,
        "POST",
        "/api/device/local",
        Some(json!({"name": "Other", "owner_name": "Ada", "plugins": ["example.elsewhere"]})),
    )
    .await;
    assert_eq!(refused.status(), 400);
    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["workspaces"].as_array().map(Vec::len), Some(1));

    // Without a choice, a new workspace starts with every plugin, like the
    // demonstration.
    let created = send(
        &shell,
        "POST",
        "/api/device/local",
        Some(json!({"name": "Every", "owner_name": "Ada"})),
    )
    .await;
    assert_eq!(created.status(), 200, "{}", json_body(&created));
    let listed = json_body(&send(&shell, "GET", "/api/device/local/plugins", None).await);
    for id in ["platform.sales", "platform.contacts", "platform.activities"] {
        assert_eq!(enabled(&listed, id), Some(json!(true)), "{id}");
    }
}
