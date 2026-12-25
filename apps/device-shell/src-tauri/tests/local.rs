//! Local workspaces through the `limiara://` scheme, as the sign-in screen
//! and the app's bar reach them: listed, created, opened, closed and
//! deleted, every delete only after the phone's owner check passes.

use async_trait::async_trait;
use device_shell::backup::{ChosenFolder, Files, Picked, Shared};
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
    shell_with_keys(
        directory,
        Arc::new(platform_device::backup::MemoryBackupKeys::default()),
    )
}

fn shell_with_keys(
    directory: &std::path::Path,
    backup_keys: Arc<dyn platform_device::backup::BackupKeyStore>,
) -> Shell {
    shell_over(
        directory,
        backup_keys,
        Arc::new(MemoryLocalWorkspaces::default()),
        Arc::new(platform_device::auto_backup::DirectoryFolders),
    )
}

fn shell_over(
    directory: &std::path::Path,
    backup_keys: Arc<dyn platform_device::backup::BackupKeyStore>,
    local_workspaces: Arc<MemoryLocalWorkspaces>,
    backup_folders: Arc<dyn platform_device::auto_backup::BackupFolders>,
) -> Shell {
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
            local_workspaces,
            local_keys: Arc::new(MemoryLocalKeys::default()),
            backup_keys,
            backup_folders,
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
    assert_eq!(empty["can_export"], false, "no file sheets by default");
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
    assert_eq!(carried["plugins"].as_array().map(Vec::len), Some(5));
    for id in ["platform.fieldservice", "platform.themes"] {
        assert!(
            carried["plugins"]
                .as_array()
                .is_some_and(|plugins| plugins.iter().any(|plugin| plugin["id"] == id)),
            "{id} missing from {carried}"
        );
    }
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

/// The platform's file sheets, scripted: a shared file is copied out, as
/// "Save to Files" would, and a pick hands over a copy of a file chosen.
struct Sheets {
    /// Where shared files land, as the member's Files would hold them.
    saved: std::path::PathBuf,
    /// What the sheet answers: share, cancel, or fail.
    share: Mutex<&'static str>,
    shared: Mutex<Vec<std::path::PathBuf>>,
    /// The file the picker hands a copy of; `None` cancels.
    pick: Mutex<Option<std::path::PathBuf>>,
    /// Where the picker's copies go, as iOS puts them in the app's container.
    inbox: std::path::PathBuf,
    /// The folder the folder picker answers; `None` cancels.
    folder: Mutex<Option<std::path::PathBuf>>,
    /// How many times the folder picker was shown.
    folder_asked: AtomicUsize,
}

impl Sheets {
    fn new(directory: &std::path::Path) -> Arc<Self> {
        let saved = directory.join("saved");
        let inbox = directory.join("inbox");
        std::fs::create_dir_all(&saved).expect("saved");
        std::fs::create_dir_all(&inbox).expect("inbox");
        Arc::new(Self {
            saved,
            share: Mutex::new("shared"),
            shared: Mutex::new(Vec::new()),
            pick: Mutex::new(None),
            inbox,
            folder: Mutex::new(None),
            folder_asked: AtomicUsize::new(0),
        })
    }

    fn shared(&self) -> Vec<std::path::PathBuf> {
        self.shared.lock().expect("shared").clone()
    }

    fn inbox_files(&self) -> usize {
        std::fs::read_dir(&self.inbox).expect("inbox").count()
    }
}

#[async_trait]
impl Files for Sheets {
    fn available(&self) -> bool {
        true
    }

    async fn share(&self, path: &std::path::Path) -> Shared {
        let answer = *self.share.lock().expect("share");
        match answer {
            "shared" => {
                let name = path.file_name().expect("a file name");
                let kept = self.saved.join(name);
                std::fs::copy(path, &kept).expect("save");
                self.shared.lock().expect("shared").push(kept);
                Shared::Shared
            }
            "cancelled" => Shared::Cancelled,
            _ => Shared::Unavailable("the sheet failed".into()),
        }
    }

    async fn pick(&self) -> Picked {
        match self.pick.lock().expect("pick").clone() {
            Some(original) => {
                let copy = self.inbox.join(original.file_name().expect("a file name"));
                std::fs::copy(&original, &copy).expect("copy");
                Picked::File(copy)
            }
            None => Picked::Cancelled,
        }
    }

    async fn choose_folder(&self) -> ChosenFolder {
        self.folder_asked.fetch_add(1, Ordering::SeqCst);
        match self.folder.lock().expect("folder").clone() {
            // `DirectoryFolders` reads the bookmark as the folder's path.
            Some(folder) => ChosenFolder::Chosen {
                bookmark: folder.to_string_lossy().into_owned().into_bytes(),
                name: "Backups\u{202e}".into(),
            },
            None => ChosenFolder::Cancelled,
        }
    }
}

fn backups_in(folder: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("folder")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.ends_with(".workspace-backup"))
        .collect();
    names.sort();
    names
}

/// When the first listed workspace's last backup was made, as the list
/// says it.
async fn last_backup(shell: &Shell) -> Value {
    let list = json_body(&send(shell, "GET", "/api/device/local", None).await);
    list["workspaces"][0]["last_backup_at"].clone()
}

fn scratch_files(scratch: &std::path::Path) -> usize {
    std::fs::read_dir(scratch)
        .map(|entries| entries.count())
        .unwrap_or(0)
}

#[tokio::test]
async fn a_backup_is_offered_after_the_owner_check_and_restores_with_its_recovery_key() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Declined);
    let sheets = Sheets::new(directory.path());
    let scratch = directory.path().join("scratch");
    let shell = shell(directory.path())
        .with_owner_check(owner.clone())
        .with_files(sheets.clone(), scratch.clone());
    let id = create(&shell, "Notebook").await;

    // No backup key yet: its recovery key comes first, before any owner
    // check or export sheet.
    let first = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(first.status(), 409);
    assert_eq!(json_body(&first)["code"], "local.recovery_key_first");
    assert!(owner.asked().is_empty());
    assert!(sheets.shared().is_empty());

    // Declined: no key is made.
    let declined = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
    assert_eq!(declined.status(), 403);
    assert_eq!(json_body(&declined)["code"], "device.owner_check_declined");
    assert!(
        owner.asked()[0].ends_with(": Notebook"),
        "{:?}",
        owner.asked()
    );
    let still = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(json_body(&still)["code"], "local.recovery_key_first");

    // Passed: the recovery key, then a backup that is offered.
    owner.answer(OwnerVerdict::Passed);
    let key = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
    assert_eq!(key.status(), 200);
    let recovery_key = json_body(&key)["recovery_key"]
        .as_str()
        .expect("recovery key")
        .to_owned();
    owner.answer(OwnerVerdict::Declined);
    let refused = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(refused.status(), 403);
    assert!(sheets.shared().is_empty());
    owner.answer(OwnerVerdict::Passed);
    // A sheet closed without saving made no backup the member has.
    *sheets.share.lock().expect("share") = "cancelled";
    let cancelled = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(json_body(&cancelled)["outcome"], "cancelled");
    assert_eq!(last_backup(&shell).await, Value::Null);
    *sheets.share.lock().expect("share") = "shared";
    let backed_up = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(backed_up.status(), 200, "{}", json_body(&backed_up));
    // The question before a delete says when the last one was made.
    let made_at = last_backup(&shell).await;
    assert!(made_at.is_string(), "{made_at}");
    let backed_up = json_body(&backed_up);
    assert_eq!(backed_up["outcome"], "shared");
    assert_eq!(backed_up["recovery_key"], Value::Null);
    assert_eq!(scratch_files(&scratch), 0, "the app keeps no copy");
    let backup = sheets.shared()[0].clone();
    assert!(backup
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".workspace-backup") && !name.contains("Notebook")));

    // Deleted, the device no longer holds the key.
    let deleted = send(&shell, "DELETE", &format!("/api/device/local/{id}"), None).await;
    assert_eq!(deleted.status(), 200);

    // The picker's copy is restored once the recovery key is given.
    *sheets.pick.lock().expect("pick") = Some(backup.clone());
    let needed = send(&shell, "POST", "/api/device/local/restore", Some(json!({}))).await;
    assert_eq!(needed.status(), 422);
    assert_eq!(json_body(&needed)["code"], "local.recovery_key_needed");
    assert_eq!(sheets.inbox_files(), 1, "kept for the key");
    let wrong = send(
        &shell,
        "POST",
        "/api/device/local/restore",
        Some(json!({"retry": true, "recovery_key": "0000-0000-0000-0000-0000-0000-0000-0000"})),
    )
    .await;
    assert_eq!(wrong.status(), 422);
    assert_eq!(json_body(&wrong)["code"], "local.backup_unreadable");
    let restored = send(
        &shell,
        "POST",
        "/api/device/local/restore",
        Some(json!({"retry": true, "recovery_key": recovery_key})),
    )
    .await;
    assert_eq!(restored.status(), 200, "{}", json_body(&restored));
    let restored = json_body(&restored);
    assert_eq!(restored["restored"]["id"], id.as_str());
    assert_eq!(restored["restored"]["name"], "Notebook");
    // A feature with no records of its own is not in a backup, so it is
    // off, and named for the member.
    assert_eq!(restored["restored"]["features_off"], json!(["Themes"]));
    assert_eq!(sheets.inbox_files(), 0, "the copy is deleted");
    let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
    assert_eq!(list["workspaces"][0]["id"], id.as_str());
    assert_eq!(list["can_export"], true);
    // The backup it came from is still the last one made.
    assert_eq!(list["workspaces"][0]["last_backup_at"], made_at);

    // The member's file is only read.
    assert!(backup.exists());

    // Restoring it again: the workspace is already here, and the copy goes.
    let again = send(
        &shell,
        "POST",
        "/api/device/local/restore",
        Some(json!({"recovery_key": recovery_key})),
    )
    .await;
    assert_eq!(again.status(), 409);
    assert_eq!(json_body(&again)["code"], "local.backup_already_here");
    assert_eq!(sheets.inbox_files(), 0);
    let nothing = send(
        &shell,
        "POST",
        "/api/device/local/restore",
        Some(json!({"retry": true})),
    )
    .await;
    assert_eq!(nothing.status(), 409);
    assert_eq!(json_body(&nothing)["code"], "device.no_backup_picked");
}

#[tokio::test]
async fn a_readable_export_and_a_new_recovery_key_need_the_owner_check() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Passed);
    let sheets = Sheets::new(directory.path());
    let scratch = directory.path().join("scratch");
    let shell = shell(directory.path())
        .with_owner_check(owner.clone())
        .with_files(sheets.clone(), scratch.clone());
    create(&shell, "Notebook").await;

    let exported = send(&shell, "POST", "/api/device/local/export", None).await;
    assert_eq!(exported.status(), 200, "{}", json_body(&exported));
    assert_eq!(json_body(&exported)["recovery_key"], Value::Null);
    let zip = sheets.shared()[0].clone();
    assert_eq!(zip.extension().and_then(|ext| ext.to_str()), Some("zip"));
    assert_eq!(scratch_files(&scratch), 0);

    // Cancelled or failing, the sheet leaves no copy either.
    *sheets.share.lock().expect("share") = "cancelled";
    let cancelled = json_body(&send(&shell, "POST", "/api/device/local/export", None).await);
    assert_eq!(cancelled["outcome"], "cancelled");
    let key = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
    assert_eq!(key.status(), 200);
    let key = json_body(&key)["recovery_key"]
        .as_str()
        .expect("key")
        .to_owned();
    assert_eq!(key.len(), 39, "eight groups of four");
    *sheets.share.lock().expect("share") = "failed";
    let failed = json_body(&send(&shell, "POST", "/api/device/local/backup", None).await);
    assert_eq!(failed["outcome"], "unavailable");
    assert_eq!(scratch_files(&scratch), 0);
    assert_eq!(owner.asked().len(), 4);

    owner.answer(OwnerVerdict::Declined);
    let refused = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
    assert_eq!(refused.status(), 403);

    // Closed, there is nothing to export, and nothing is asked.
    owner.answer(OwnerVerdict::Passed);
    send(&shell, "DELETE", "/api/device/session", None).await;
    let asked = owner.asked().len();
    let closed = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(closed.status(), 409);
    assert_eq!(json_body(&closed)["code"], "local.not_open");
    assert_eq!(owner.asked().len(), asked);

    // A cancelled pick restores nothing.
    let cancelled = send(&shell, "POST", "/api/device/local/restore", Some(json!({}))).await;
    assert_eq!(cancelled.status(), 200);
    assert_eq!(json_body(&cancelled)["restored"], Value::Null);
}

#[tokio::test]
async fn without_file_sheets_nothing_is_exported_or_asked() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Passed);
    let shell = shell(directory.path()).with_owner_check(owner.clone());
    create(&shell, "Notebook").await;
    for route in ["backup", "export"] {
        let refused = send(&shell, "POST", &format!("/api/device/local/{route}"), None).await;
        assert_eq!(refused.status(), 503);
        assert_eq!(json_body(&refused)["code"], "device.files_unavailable");
    }
    send(&shell, "DELETE", "/api/device/session", None).await;
    let refused = send(&shell, "POST", "/api/device/local/restore", Some(json!({}))).await;
    assert_eq!(refused.status(), 503);
    assert!(owner.asked().is_empty());
}

#[test]
fn an_earlier_runs_exports_are_deleted_at_start() {
    let directory = tempfile::tempdir().expect("dir");
    let scratch = directory.path().join("scratch");
    std::fs::create_dir_all(scratch.join("left")).expect("dir");
    std::fs::write(scratch.join("left/export.zip"), "readable").expect("write");
    std::fs::write(scratch.join("stray.zip"), "readable").expect("write");
    let _shell = shell(directory.path()).with_files(Sheets::new(directory.path()), scratch.clone());
    assert!(scratch.is_dir(), "the directory, and its protection, stay");
    assert_eq!(scratch_files(&scratch), 0);
}

#[tokio::test]
async fn automatic_backups_are_turned_on_after_the_owner_check_and_follow_the_workspace() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Passed);
    let sheets = Sheets::new(directory.path());
    let folder = directory.path().join("Backups");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::write(folder.join("notes.txt"), "mine").expect("write");
    let shell = shell(directory.path())
        .with_owner_check(owner.clone())
        .with_files(sheets.clone(), directory.path().join("scratch"));
    let id = create(&shell, "Notebook").await;

    // Off until a folder is chosen, and the bar is told so.
    let status = json_body(&send(&shell, "GET", "/api/device/local/backup-folder", None).await);
    assert_eq!(status["auto_backup"]["on"], false);
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(session["auto_backup"]["on"], false);

    // No backup key yet: its recovery key comes first, before the owner
    // check or the folder picker.
    let first = send(&shell, "POST", "/api/device/local/backup-folder", None).await;
    assert_eq!(first.status(), 409);
    assert_eq!(json_body(&first)["code"], "local.recovery_key_first");
    assert!(owner.asked().is_empty());
    assert_eq!(sheets.folder_asked.load(Ordering::SeqCst), 0);
    let key = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
    assert_eq!(key.status(), 200);

    // Declined: no folder is asked for.
    owner.answer(OwnerVerdict::Declined);
    let declined = send(&shell, "POST", "/api/device/local/backup-folder", None).await;
    assert_eq!(declined.status(), 403);
    assert_eq!(sheets.folder_asked.load(Ordering::SeqCst), 0);
    let asked = owner.asked();
    assert_eq!(
        asked.last().map(String::as_str),
        Some("Back up this local workspace automatically to a folder: Notebook")
    );

    // Cancelled in the picker: still off.
    owner.answer(OwnerVerdict::Passed);
    let cancelled = send(&shell, "POST", "/api/device/local/backup-folder", None).await;
    assert_eq!(cancelled.status(), 200);
    let cancelled = json_body(&cancelled);
    assert_eq!(cancelled["outcome"], "cancelled");
    assert_eq!(cancelled["auto_backup"]["on"], false);
    assert!(backups_in(&folder).is_empty());

    // Chosen: backed up at once. The folder's name is shown without its
    // invisible formatting, and the bookmark never.
    *sheets.folder.lock().expect("folder") = Some(folder.clone());
    let chosen = send(&shell, "POST", "/api/device/local/backup-folder", None).await;
    assert_eq!(chosen.status(), 200, "{}", json_body(&chosen));
    let chosen = json_body(&chosen);
    assert_eq!(chosen["outcome"], "chosen");
    assert_eq!(chosen["auto_backup"]["on"], true);
    assert_eq!(chosen["auto_backup"]["folder_name"], "Backups");
    assert!(chosen["auto_backup"]["last_backup_at"].is_string());
    assert_eq!(chosen["auto_backup"]["failure"], Value::Null);
    assert_eq!(
        last_backup(&shell).await,
        chosen["auto_backup"]["last_backup_at"]
    );
    assert!(!chosen.to_string().contains(&*folder.to_string_lossy()));
    assert_eq!(backups_in(&folder).len(), 1);
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(session["auto_backup"]["folder_name"], "Backups");
    assert!(!session.to_string().contains(&*folder.to_string_lossy()));

    // Closed unchanged: no new backup.
    send(&shell, "DELETE", "/api/device/session", None).await;
    shell.backups_settled().await;
    assert_eq!(backups_in(&folder).len(), 1);

    // A plugin turned off is a change: closing backs it up.
    let opened = send(&shell, "POST", &format!("/api/device/local/{id}"), None).await;
    assert_eq!(opened.status(), 200);
    let plugins = json_body(&send(&shell, "GET", "/api/device/local/plugins", None).await);
    let plugin = plugins["plugins"]
        .as_array()
        // The last one: nothing installed before it depends on it.
        .and_then(|plugins| {
            plugins
                .iter()
                .rev()
                .find(|plugin| plugin["enabled"] == true)
        })
        .and_then(|plugin| plugin["id"].as_str())
        .expect("an enabled plugin")
        .to_owned();
    let changed = send(
        &shell,
        "PUT",
        "/api/device/local/plugins",
        Some(json!({"enabled": {plugin: false}})),
    )
    .await;
    assert_eq!(changed.status(), 200, "{}", json_body(&changed));
    shell.backups_settled().await;
    // Not a day old yet: the change waits for the close.
    assert_eq!(backups_in(&folder).len(), 1);
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    send(&shell, "DELETE", "/api/device/session", None).await;
    shell.backups_settled().await;
    assert_eq!(backups_in(&folder).len(), 2);

    // Turned off: no owner check, and the backups stay.
    send(&shell, "POST", &format!("/api/device/local/{id}"), None).await;
    let asked = owner.asked().len();
    let stopped = send(&shell, "DELETE", "/api/device/local/backup-folder", None).await;
    assert_eq!(stopped.status(), 200);
    assert_eq!(json_body(&stopped)["auto_backup"]["on"], false);
    assert_eq!(owner.asked().len(), asked);
    assert_eq!(backups_in(&folder).len(), 2);
    assert!(folder.join("notes.txt").exists());

    // Closed, there is no workspace to set up, and nothing is asked.
    send(&shell, "DELETE", "/api/device/session", None).await;
    shell.backups_settled().await;
    for method in ["GET", "POST", "DELETE"] {
        let closed = send(&shell, method, "/api/device/local/backup-folder", None).await;
        assert_eq!(closed.status(), 409, "{method}");
        assert_eq!(json_body(&closed)["code"], "local.not_open");
    }
    assert_eq!(owner.asked().len(), asked);
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert!(session.get("auto_backup").is_none(), "{session}");
}

#[tokio::test]
async fn a_folder_cannot_be_chosen_without_file_sheets() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Passed);
    let shell = shell(directory.path()).with_owner_check(owner.clone());
    create(&shell, "Notebook").await;
    let refused = send(&shell, "POST", "/api/device/local/backup-folder", None).await;
    assert_eq!(refused.status(), 503);
    assert_eq!(json_body(&refused)["code"], "device.files_unavailable");
    assert!(owner.asked().is_empty());
}

#[tokio::test]
async fn the_backup_key_is_shared_after_the_owner_check_and_unshared_without_one() {
    use platform_device::backup::{MemoryBackupKeys, MemorySharedBackupKeys};
    let directory = tempfile::tempdir().expect("dir");
    let shared = Arc::new(MemorySharedBackupKeys::default());
    let owner = Scripted::new(OwnerVerdict::Passed);
    let sheets = Sheets::new(directory.path());
    let shell = shell_with_keys(
        directory.path(),
        Arc::new(MemoryBackupKeys::with_shared(shared.clone())),
    )
    .with_owner_check(owner.clone())
    .with_files(sheets.clone(), directory.path().join("scratch"));
    create(&shell, "Notebook").await;
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(session["key_sharing"], false, "{session}");

    // No key yet: refused before the member is asked anything.
    let first = send(&shell, "POST", "/api/device/local/backup-key-sharing", None).await;
    assert_eq!(first.status(), 409);
    assert_eq!(json_body(&first)["code"], "local.recovery_key_first");
    assert!(owner.asked().is_empty());
    let key = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
    assert_eq!(key.status(), 200);

    // Declined, nothing is shared.
    owner.answer(OwnerVerdict::Declined);
    let declined = send(&shell, "POST", "/api/device/local/backup-key-sharing", None).await;
    assert_eq!(declined.status(), 403);
    assert!(shared.ids().is_empty());
    owner.answer(OwnerVerdict::Passed);
    let on = send(&shell, "POST", "/api/device/local/backup-key-sharing", None).await;
    assert_eq!(on.status(), 200, "{}", json_body(&on));
    assert_eq!(json_body(&on)["key_sharing"], true);
    assert_eq!(shared.ids().len(), 1);
    assert_eq!(
        owner.asked().last().map(String::as_str),
        Some("Keep this local workspace's backup key in iCloud Keychain: Notebook")
    );
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert_eq!(session["key_sharing"], true);

    // Turning it off asks nothing.
    let asked = owner.asked().len();
    let off = send(
        &shell,
        "DELETE",
        "/api/device/local/backup-key-sharing",
        None,
    )
    .await;
    assert_eq!(off.status(), 200);
    assert_eq!(json_body(&off)["key_sharing"], false);
    assert!(shared.ids().is_empty());
    assert_eq!(owner.asked().len(), asked);

    // Closed, the status says nothing about it.
    send(&shell, "DELETE", "/api/device/session", None).await;
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert!(session.get("key_sharing").is_none(), "{session}");
}

#[tokio::test]
async fn a_device_without_icloud_keychain_offers_no_sharing() {
    let directory = tempfile::tempdir().expect("dir");
    let owner = Scripted::new(OwnerVerdict::Passed);
    let shell = shell(directory.path()).with_owner_check(owner.clone());
    create(&shell, "Notebook").await;
    let session = json_body(&send(&shell, "GET", "/api/device/session", None).await);
    assert!(session.get("key_sharing").is_none(), "{session}");
    let refused = send(&shell, "POST", "/api/device/local/backup-key-sharing", None).await;
    assert_eq!(refused.status(), 503);
    assert_eq!(json_body(&refused)["code"], "local.key_sharing_unavailable");
    assert!(owner.asked().is_empty());
}

/// Reports as the phone keeps them: the export writes what it is given.
struct KeptReports(usize);

impl device_shell::energy::EnergySource for KeptReports {
    fn reports(&self) -> Result<Vec<device_system::EnergyReport>, String> {
        Ok(Vec::new())
    }

    fn export(&self, path: &std::path::Path) -> Result<usize, String> {
        std::fs::write(path, format!("{{\"format\":1,\"reports\":{}}}", self.0))
            .map_err(|error| error.to_string())?;
        Ok(self.0)
    }
}

#[tokio::test]
async fn battery_reports_are_exported_through_the_sheet_and_no_copy_is_kept() {
    let directory = tempfile::tempdir().expect("dir");
    let scratch = directory.path().join("scratch");
    let sheets = Sheets::new(directory.path());

    // Off the phone there is nothing to export.
    let elsewhere = shell(directory.path()).with_files(sheets.clone(), scratch.clone());
    let refused = send(&elsewhere, "POST", "/api/device/energy/export", None).await;
    assert_eq!(refused.status(), 404);
    assert_eq!(json_body(&refused)["code"], "device.energy_not_kept");

    let kept = shell(directory.path())
        .with_energy(Arc::new(KeptReports(2)))
        .with_files(sheets.clone(), scratch.clone());
    assert_eq!(
        send(&kept, "GET", "/api/device/energy/export", None)
            .await
            .status(),
        405
    );
    let exported = send(&kept, "POST", "/api/device/energy/export", None).await;
    assert_eq!(exported.status(), 200);
    assert_eq!(exported.headers()["cache-control"], "no-store");
    let body = json_body(&exported);
    assert_eq!(body["outcome"], "shared");
    assert_eq!(body["reports"], 2);
    let shared = sheets.shared();
    assert_eq!(shared.len(), 1);
    assert_eq!(
        shared[0].file_name().and_then(|name| name.to_str()),
        Some("battery-reports.json")
    );
    assert_eq!(scratch_files(&scratch), 0, "the app kept a copy");

    *sheets.share.lock().expect("share") = "cancelled";
    let cancelled = send(&kept, "POST", "/api/device/energy/export", None).await;
    assert_eq!(json_body(&cancelled)["outcome"], "cancelled");
    assert_eq!(scratch_files(&scratch), 0, "the app kept a copy");

    // No reports yet: nothing is offered.
    let empty = shell_with_no_reports(directory.path(), sheets.clone(), &scratch);
    let none = send(&empty, "POST", "/api/device/energy/export", None).await;
    assert_eq!(none.status(), 409);
    assert_eq!(json_body(&none)["code"], "device.energy_none_yet");
    assert_eq!(scratch_files(&scratch), 0);

    // Without file sheets nothing is written.
    let no_sheets = shell(directory.path()).with_energy(Arc::new(KeptReports(2)));
    let refused = send(&no_sheets, "POST", "/api/device/energy/export", None).await;
    assert_eq!(refused.status(), 503);
    assert_eq!(json_body(&refused)["code"], "device.files_unavailable");
}

fn shell_with_no_reports(
    directory: &std::path::Path,
    sheets: Arc<Sheets>,
    scratch: &std::path::Path,
) -> Shell {
    shell(directory)
        .with_energy(Arc::new(KeptReports(0)))
        .with_files(sheets, scratch.to_path_buf())
}

/// Sharing with the workspace needs a signed-in server workspace on a
/// device that keeps reports; the route answers its state and refuses
/// what it cannot do.
#[tokio::test]
async fn sharing_battery_days_is_unavailable_until_signed_in_on_the_phone() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    let state = send(&shell, "GET", "/api/device/energy/sharing", None).await;
    assert_eq!(state.status(), 200);
    assert_eq!(state.headers()["cache-control"], "no-store");
    let body = json_body(&state);
    assert_eq!(body["available"], false);
    assert_eq!(body["on"], false);

    let invalid = send(
        &shell,
        "PUT",
        "/api/device/energy/sharing",
        Some(serde_json::json!({"on": "yes"})),
    )
    .await;
    assert_eq!(invalid.status(), 400);
    assert_eq!(json_body(&invalid)["code"], "device.energy_sharing_invalid");
    // Off the phone: nothing to share.
    let elsewhere = send(
        &shell,
        "PUT",
        "/api/device/energy/sharing",
        Some(serde_json::json!({"on": true})),
    )
    .await;
    assert_eq!(elsewhere.status(), 404);
    assert_eq!(json_body(&elsewhere)["code"], "device.energy_not_kept");

    // On the phone, but signed out.
    shell
        .controller()
        .set_energy_days(Arc::new(device_shell::energy::ShareableDays(Arc::new(
            KeptReports(0),
        ))));
    let signed_out = send(
        &shell,
        "PUT",
        "/api/device/energy/sharing",
        Some(serde_json::json!({"on": true})),
    )
    .await;
    assert_eq!(signed_out.status(), 401);
    assert_eq!(json_body(&signed_out)["code"], "auth.signed_out");
    assert_eq!(
        send(&shell, "POST", "/api/device/energy/sharing", None)
            .await
            .status(),
        405
    );
}

/// The New Contact screen, answering as the member would.
struct Screen(device_shell::contact_add::Added);

impl device_shell::contact_add::ContactAdder for Screen {
    fn add(
        &self,
        _: &device_shell::contact_add::NewContact,
    ) -> Result<device_shell::contact_add::Added, String> {
        Ok(self.0)
    }
}

/// The open workspace as the shell reaches it, counting the saves it
/// records.
struct Counted {
    controller: Arc<Controller>,
    recorded: AtomicUsize,
}

#[async_trait]
impl device_shell::contact_add::ExportWorkspace for Counted {
    async fn allowed(&self) -> Option<bool> {
        self.controller.allowed().await
    }
    async fn record(&self, object: &str, record: &str) -> Option<Value> {
        self.controller.record(object, record).await
    }
    async fn object(&self, object: &str) -> Option<Value> {
        self.controller.object(object).await
    }
    async fn exported(
        &self,
        object: &str,
        record: &str,
        id: uuid::Uuid,
    ) -> Result<(), device_shell::contact_add::ExportError> {
        self.controller.exported(object, record, id).await?;
        self.recorded.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// Add to Contacts in a phone-only workspace behaves as with a server
/// (ADR 0052): refused until the owner allows it; then Done is recorded in
/// the workspace itself and answered `saved`, and Cancel records nothing.
#[tokio::test]
async fn add_to_contacts_works_in_a_local_workspace() {
    use device_shell::contact_add::{Added, ContactAdds, ExportWorkspace};
    let directory = tempfile::tempdir().expect("dir");
    let base = shell(directory.path());
    let counted = Arc::new(Counted {
        controller: base.controller().clone(),
        recorded: AtomicUsize::new(0),
    });
    // The shell's own controller is the workspace the counter reaches.
    let shell = base.with_contact_add(ContactAdds::new(
        Some(Arc::new(Screen(Added::Saved))),
        counted.clone() as Arc<dyn ExportWorkspace>,
    ));
    create(&shell, "Notebook").await;
    let workspaces = json_body(&send(&shell, "GET", "/api/v1/workspaces", None).await);
    let workspace = workspaces["data"][0]["id"].as_str().expect("id").to_owned();
    let api = |rest: &str| format!("/api/v1/workspaces/{workspace}{rest}");
    let ok = |response: Response<Vec<u8>>| {
        assert!(
            response.status().is_success(),
            "{}: {}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        serde_json::from_slice::<Value>(response.body()).unwrap_or(Value::Null)
    };
    ok(send(
        &shell,
        "POST",
        &api("/objects"),
        Some(json!({"name": "customer", "label": "Customer", "plural_label": "Customers"})),
    )
    .await);
    ok(send(
        &shell,
        "POST",
        &api("/objects/custom:customer/fields"),
        Some(json!({"name": "phone", "label": "Phone", "field_type": "phone"})),
    )
    .await);
    let ana = ok(send(
        &shell,
        "POST",
        &api("/objects/custom:customer/records"),
        Some(json!({"name": "Ana Silva", "custom:phone": "+351912345678"})),
    )
    .await);
    let asked = json!({
        "object": "custom:customer", "record": ana["id"],
        // As the record keeps it, and the web sends it.
        "givenName": "Ana Silva", "phones": [ana["custom:phone"]],
    });

    // Off by default.
    let state = json_body(&send(&shell, "GET", "/api/device/contacts/add", None).await);
    assert_eq!(state, json!({"available": true, "on": false}));
    let refused = send(
        &shell,
        "POST",
        "/api/device/contacts/add",
        Some(asked.clone()),
    )
    .await;
    assert_eq!(refused.status(), 403);
    assert_eq!(json_body(&refused)["code"], "contacts_add.off");

    // The owner allows it in the workspace's settings.
    let settings = ok(send(&shell, "GET", &api("/objects/workspace-settings"), None).await);
    ok(send(
        &shell,
        "PUT",
        &api("/objects/workspace-settings"),
        Some(json!({"contacts_export_ios": true, "expected_version": settings["version"]})),
    )
    .await);
    let state = json_body(&send(&shell, "GET", "/api/device/contacts/add", None).await);
    assert_eq!(state, json!({"available": true, "on": true}));

    // Done: recorded in the workspace once, and answered saved.
    let saved = send(
        &shell,
        "POST",
        "/api/device/contacts/add",
        Some(asked.clone()),
    )
    .await;
    assert_eq!(json_body(&saved), json!({"result": "saved"}));
    assert_eq!(counted.recorded.load(Ordering::SeqCst), 1);

    // Cancel: nothing recorded.
    let cancelling = shell.with_contact_add(ContactAdds::new(
        Some(Arc::new(Screen(Added::Cancelled))),
        counted.clone() as Arc<dyn ExportWorkspace>,
    ));
    let cancelled = send(&cancelling, "POST", "/api/device/contacts/add", Some(asked)).await;
    assert_eq!(json_body(&cancelled), json!({"result": "cancelled"}));
    assert_eq!(counted.recorded.load(Ordering::SeqCst), 1);
}

/// Only the iPhone app opens Messages (ADR 0041 §9): a shell built without
/// the phone's opener, as the desktop and Android shells are, says it
/// cannot and opens nothing, and its answers are never cached.
#[tokio::test]
async fn a_shell_without_messages_says_so_and_opens_nothing() {
    let directory = tempfile::tempdir().expect("dir");
    let shell = shell(directory.path());
    let state = send(&shell, "GET", "/api/device/message", None).await;
    assert_eq!(state.status(), http::StatusCode::OK);
    assert_eq!(json_body(&state), json!({"available": false}));
    assert_eq!(
        state
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    let refused = send(
        &shell,
        "POST",
        "/api/device/message",
        Some(json!({"to": "+351912345678", "body": "Hi"})),
    )
    .await;
    assert_eq!(refused.status(), http::StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json_body(&refused)["code"], "message.unavailable");
}

/// A phone that takes every link, and keeps what it was given.
struct TakingPhone(std::sync::Mutex<Vec<String>>);

impl device_shell::message_open::MessageOpener for TakingPhone {
    fn open(&self, link: &device_shell::message_open::MessageLink) -> Result<bool, String> {
        self.0.lock().expect("lock").push(link.as_str().to_owned());
        Ok(true)
    }
}

/// With the phone's opener, the shell opens the one link it built, and its
/// answers carry the shell's security headers and are never cached.
#[tokio::test]
async fn a_shell_with_messages_opens_the_link_it_built() {
    let directory = tempfile::tempdir().expect("dir");
    let phone = Arc::new(TakingPhone(std::sync::Mutex::new(Vec::new())));
    let shell =
        shell(directory.path()).with_message_open(device_shell::message_open::MessageOpens::new(
            Some(phone.clone() as Arc<dyn device_shell::message_open::MessageOpener>),
        ));
    let state = send(&shell, "GET", "/api/device/message", None).await;
    assert_eq!(json_body(&state), json!({"available": true}));
    let opened = send(
        &shell,
        "POST",
        "/api/device/message",
        Some(json!({"to": "+351912345678", "body": "Hi Maria & Co"})),
    )
    .await;
    assert_eq!(opened.status(), http::StatusCode::OK);
    assert_eq!(json_body(&opened), json!({"opened": true}));
    assert_eq!(
        *phone.0.lock().expect("lock"),
        ["sms:+351912345678&body=Hi%20Maria%20%26%20Co"]
    );
    for response in [&state, &opened] {
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        assert_eq!(header("cache-control"), Some("no-store"));
        assert_eq!(header("x-content-type-options"), Some("nosniff"));
        assert!(header("content-security-policy").is_some());
    }
    let refused = send(
        &shell,
        "POST",
        "/api/device/message",
        Some(json!({"to": "tel:912345678", "body": "Hi"})),
    )
    .await;
    assert_eq!(refused.status(), http::StatusCode::BAD_REQUEST);
    assert_eq!(phone.0.lock().expect("lock").len(), 1);
}

/// A backup opens only with the recovery key it was made under: the list
/// says that the last one needs an earlier key, and nothing about either;
/// with automatic backups on, one is made under the new key at once.
#[tokio::test]
async fn a_new_recovery_key_says_that_the_last_backup_needs_the_earlier_one() {
    let directory = tempfile::tempdir().expect("dir");
    let sheets = Sheets::new(directory.path());
    let folder = directory.path().join("Backups");
    std::fs::create_dir_all(&folder).expect("folder");
    let shell = shell(directory.path())
        .with_owner_check(Scripted::new(OwnerVerdict::Passed))
        .with_files(sheets.clone(), directory.path().join("scratch"));
    create(&shell, "Notebook").await;
    let earlier_key = || async {
        let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
        list["workspaces"][0]["last_backup_earlier_key"].clone()
    };
    let new_key = || async {
        let made = send(&shell, "POST", "/api/device/local/recovery-key", None).await;
        assert_eq!(made.status(), 200);
    };
    new_key().await;
    assert_eq!(earlier_key().await, false);
    *sheets.share.lock().expect("share") = "shared";
    let made = send(&shell, "POST", "/api/device/local/backup", None).await;
    assert_eq!(json_body(&made)["outcome"], "shared");
    assert_eq!(earlier_key().await, false);
    new_key().await;
    shell.backups_settled().await;
    assert_eq!(earlier_key().await, true);

    *sheets.folder.lock().expect("folder") = Some(folder.clone());
    let chosen = send(&shell, "POST", "/api/device/local/backup-folder", None).await;
    assert_eq!(chosen.status(), 200);
    assert_eq!(earlier_key().await, false);
    assert_eq!(backups_in(&folder).len(), 1);
    new_key().await;
    shell.backups_settled().await;
    assert_eq!(backups_in(&folder).len(), 2);
    assert_eq!(earlier_key().await, false);
}

/// Folders on the file system whose writes wait until told, as a slow
/// provider's would.
struct HeldFolders {
    held: tokio::sync::watch::Sender<bool>,
    started: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl platform_device::auto_backup::BackupFolders for HeldFolders {
    async fn write(
        &self,
        bookmark: &[u8],
        file: &std::path::Path,
        name: &str,
    ) -> Result<platform_device::auto_backup::FolderWrite, platform_device::auto_backup::FolderError>
    {
        self.started.fetch_add(1, Ordering::SeqCst);
        let _ = self.held.subscribe().wait_for(|held| !held).await;
        platform_device::auto_backup::DirectoryFolders
            .write(bookmark, file, name)
            .await
    }

    async fn delete(
        &self,
        bookmark: &[u8],
        names: &[String],
    ) -> Result<(), platform_device::auto_backup::FolderError> {
        platform_device::auto_backup::DirectoryFolders
            .delete(bookmark, names)
            .await
    }
}

/// A recovery key replaced while a backup is still being written is answered
/// at once, and its own backup follows that one: once, and not lost among
/// the changes that ask for nothing more meanwhile.
#[tokio::test]
async fn a_new_recovery_keys_backup_follows_one_still_being_written() {
    use platform_device::app::LocalWorkspaces;
    let wait = std::time::Duration::from_secs(10);
    let directory = tempfile::tempdir().expect("dir");
    let folder = directory.path().join("Backups");
    std::fs::create_dir_all(&folder).expect("folder");
    let sheets = Sheets::new(directory.path());
    *sheets.folder.lock().expect("folder") = Some(folder.clone());
    let list = Arc::new(MemoryLocalWorkspaces::default());
    let folders = Arc::new(HeldFolders {
        held: tokio::sync::watch::Sender::new(false),
        started: std::sync::atomic::AtomicUsize::new(0),
    });
    let shell = shell_over(
        directory.path(),
        Arc::new(platform_device::backup::MemoryBackupKeys::default()),
        list.clone(),
        folders.clone(),
    )
    .with_owner_check(Scripted::new(OwnerVerdict::Passed))
    .with_files(sheets, directory.path().join("scratch"));
    create(&shell, "Notebook").await;
    let post = |route: &'static str| {
        let shell = &shell;
        async move {
            let path = format!("/api/device/local/{route}");
            let answer = tokio::time::timeout(wait, send(shell, "POST", &path, None))
                .await
                .expect("answered while the folder is slow");
            assert_eq!(answer.status(), 200, "{route}");
        }
    };
    let earlier_key = || async {
        let list = json_body(&send(&shell, "GET", "/api/device/local", None).await);
        list["workspaces"][0]["last_backup_earlier_key"].clone()
    };
    let turn = |on: bool| {
        let shell = &shell;
        async move {
            let plugins = platform_device::plugins::bundled_ids();
            let last = plugins.last().expect("a plugin").clone();
            let body = json!({"enabled": {last: on}});
            let changed = send(shell, "PUT", "/api/device/local/plugins", Some(body)).await;
            assert_eq!(changed.status(), 200);
        }
    };
    post("recovery-key").await;
    post("backup-folder").await;
    assert_eq!(backups_in(&folder).len(), 1);

    // Two days on, a change is backed up, to a folder that is slow.
    let mut kept = list.load().await.expect("list");
    let auto = kept[0].auto_backup.as_mut().expect("automatic backups");
    auto.last_backup_at = auto.last_backup_at.map(|at| at - chrono::Duration::days(2));
    list.save(&kept).await.expect("saved");
    folders.held.send_replace(true);
    turn(false).await;
    tokio::time::timeout(wait, async {
        while folders.started.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the change's backup is being written");

    post("recovery-key").await;
    turn(true).await;
    assert_eq!(backups_in(&folder).len(), 1);
    assert_eq!(earlier_key().await, true);
    folders.held.send_replace(false);
    shell.backups_settled().await;
    assert_eq!(backups_in(&folder).len(), 3);
    assert_eq!(earlier_key().await, false);
    assert_eq!(folders.started.load(Ordering::SeqCst), 3);

    // Later changes keep to one a day.
    turn(false).await;
    shell.backups_settled().await;
    assert_eq!(backups_in(&folder).len(), 3);
}
