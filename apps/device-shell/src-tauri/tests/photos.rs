//! Photos and signatures through the `limiara://` scheme (ADR 0055 §§6 and
//! 7), as the page asks for them: a scripted camera and picker stand in for
//! the phone's, and everything after them is the app's own code, down to the
//! sealed files.

use async_trait::async_trait;
use device_photos::{Available, Chosen, Copy, Taken, Unusable};
use device_shell::images::Signatures;
use device_shell::photos::{Camera, Photos};
use device_shell::{Asset, Shell};
use http::{Request, Response};
use platform_device::app::{
    AppSettings, Browser, Controller, LoopbackRedirects, MemoryLocalKeys, MemoryLocalWorkspaces,
    MemoryVault, Services,
};
use platform_device::MemoryKeys;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// 48 by 32, with a place, a camera, a profile and a comment in it.
const PHOTO: &[u8] = include_bytes!("images/photo.jpg");

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// A phone that protects the files' folder, unless it cannot just now.
#[derive(Default)]
struct Protected {
    unable: AtomicBool,
}

#[async_trait]
impl platform_device::FileProtection for Protected {
    async fn protect(&self, _: &std::path::Path) -> bool {
        !self.unable.load(Ordering::SeqCst)
    }
}

/// The phone's owner, who agrees.
struct Owner;

#[async_trait]
impl device_shell::local::OwnerCheck for Owner {
    async fn available(&self) -> bool {
        true
    }
    async fn verify(&self, _: &str) -> device_shell::local::OwnerVerdict {
        device_shell::local::OwnerVerdict::Passed
    }
}

/// A phone's camera and picker that answer what they are told.
#[derive(Default)]
struct Scripted {
    taken: Mutex<VecDeque<Result<Taken, String>>>,
    chosen: Mutex<Option<Chosen>>,
    /// What the picker was asked for, and how often the photos were let go.
    limits: Mutex<Vec<usize>>,
    finished: AtomicUsize,
    opened: AtomicUsize,
    /// Holds the camera open until it is told.
    hold: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl Scripted {
    fn wait(&self) {
        let hold = self.hold.lock().expect("hold").take();
        if let Some(hold) = hold {
            let _ = hold.recv_timeout(std::time::Duration::from_secs(5));
        }
    }

    fn next_ones(&self, taken: impl IntoIterator<Item = Result<Taken, String>>) {
        self.taken.lock().expect("taken").extend(taken);
    }

    fn picks(&self, taken: Vec<Result<Taken, String>>) {
        *self.chosen.lock().expect("chosen") = Some(Chosen::Photos(taken.len()));
        self.next_ones(taken);
    }
}

impl Camera for Scripted {
    fn available(&self) -> Result<Available, String> {
        Ok(Available {
            camera: true,
            library: true,
        })
    }
    fn take(&self) -> Result<Taken, String> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        self.wait();
        self.next()
    }
    fn choose(&self, limit: usize) -> Result<Chosen, String> {
        self.limits.lock().expect("limits").push(limit);
        self.wait();
        Ok(self
            .chosen
            .lock()
            .expect("chosen")
            .take()
            .unwrap_or(Chosen::Cancelled))
    }
    fn next(&self) -> Result<Taken, String> {
        let next = self.taken.lock().expect("taken").pop_front();
        next.unwrap_or(Ok(Taken::Done))
    }
    fn finish(&self) -> Result<(), String> {
        self.finished.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn copy() -> Copy {
    Copy {
        jpeg: PHOTO.to_vec(),
        preview: PHOTO.to_vec(),
        width: 48,
        height: 32,
    }
}

fn photo() -> Result<Taken, String> {
    Ok(Taken::Photo(copy()))
}

/// What stays on the phone when the app ends.
#[derive(Clone, Default)]
struct Kept {
    keys: Arc<MemoryKeys>,
    local_workspaces: Arc<MemoryLocalWorkspaces>,
    local_keys: Arc<MemoryLocalKeys>,
    backup_keys: Arc<platform_device::backup::MemoryBackupKeys>,
}

struct Phone {
    shell: Shell,
    camera: Arc<Scripted>,
    protection: Arc<Protected>,
    kept: Kept,
    workspace: String,
    /// The record's path, and the record.
    base: String,
    record: String,
    directory: tempfile::TempDir,
}

impl Phone {
    /// The app as it starts.
    fn start(
        directory: &std::path::Path,
        kept: &Kept,
        camera: &Arc<Scripted>,
        protection: &Arc<Protected>,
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
                keys: kept.keys.clone(),
                local_workspaces: kept.local_workspaces.clone(),
                local_keys: kept.local_keys.clone(),
                backup_keys: kept.backup_keys.clone(),
                backup_folders: Arc::new(platform_device::auto_backup::DirectoryFolders),
                browser: Arc::new(NoBrowser),
                redirects: Arc::new(
                    LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
                ),
            },
        );
        controller.set_file_protection(protection.clone());
        controller.set_signature_images(Arc::new(Signatures));
        Shell::new(
            controller,
            Arc::new(assets),
            directory.join("demonstration"),
        )
        .with_photos(Photos::new(Some(camera.clone())))
    }

    /// The app is closed and opened again, with its workspace.
    async fn restart(&mut self) {
        self.shell.controller().shut_down().await;
        self.shell = Self::start(
            self.directory.path(),
            &self.kept,
            &self.camera,
            &self.protection,
        );
        let open = format!("/api/device/local/{}", self.workspace);
        self.ok("POST", &open, None).await;
    }

    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let protection = Arc::new(Protected::default());
        let camera = Arc::new(Scripted::default());
        let kept = Kept::default();
        let shell = Self::start(directory.path(), &kept, &camera, &protection);
        let mut phone = Self {
            shell,
            camera,
            protection,
            kept,
            workspace: String::new(),
            base: String::new(),
            record: String::new(),
            directory,
        };
        phone.new_workspace().await;
        phone
    }

    /// Another workspace, open from now on, with a record of its own.
    async fn new_workspace(&mut self) {
        self.shell.controller().close_local().await;
        let made = json!({"name": "Notebook", "owner_name": "Ada"});
        self.ok("POST", "/api/device/local", Some(made)).await;
        let spaces = self.ok("GET", "/api/v1/workspaces", None).await;
        self.workspace = spaces["data"][0]["id"].as_str().expect("id").to_owned();
        let objects = format!("/api/v1/workspaces/{}/objects", self.workspace);
        let object = json!({"name": "note", "label": "Note", "plural_label": "Notes"});
        self.ok("POST", &objects, Some(object)).await;
        for (name, kind) in [("pictures", "photos"), ("mark", "signature")] {
            let field = json!({"name": name, "label": name, "field_type": kind});
            let path = format!("{objects}/custom:note/fields");
            self.ok("POST", &path, Some(field)).await;
        }
        self.new_record().await;
    }

    async fn new_record(&mut self) {
        let objects = format!("/api/v1/workspaces/{}/objects", self.workspace);
        let record = self
            .ok(
                "POST",
                &format!("{objects}/custom:note/records"),
                Some(json!({"name": "Leaking tap"})),
            )
            .await;
        self.record = record["id"].as_str().expect("id").to_owned();
        self.base = format!("{objects}/custom:note/records/{}", self.record);
    }

    /// Chooses ten photos and says how many the picker was told to take.
    async fn choose_ten(&self) -> usize {
        self.camera.picks((0..10).map(|_| photo()).collect());
        let (status, answer) = self.add("library").await;
        assert_eq!(status, 200, "{answer}");
        self.camera.taken.lock().expect("taken").clear();
        let limits = self.camera.limits.lock().expect("limits");
        *limits.last().expect("asked")
    }

    /// Neither the camera nor the picker opens for a photo that could not be
    /// kept.
    async fn opens_nothing(&self) {
        let asked = (
            self.camera.opened.load(Ordering::SeqCst),
            self.camera.limits.lock().expect("limits").len(),
        );
        for from in ["camera", "library"] {
            let (status, full) = self.add(from).await;
            assert_eq!(
                (status, &full["code"]),
                (409, &json!("files.too_many_waiting"))
            );
        }
        let after = (
            self.camera.opened.load(Ordering::SeqCst),
            self.camera.limits.lock().expect("limits").len(),
        );
        assert_eq!(after, asked);
    }

    async fn send(&self, method: &str, path: &str, body: Option<Value>) -> Response<Vec<u8>> {
        let request = Request::builder()
            .method(method)
            .uri(format!("limiara://localhost{path}"))
            .header("content-type", "application/json")
            .body(body.map_or_else(Vec::new, |body| body.to_string().into_bytes()))
            .expect("request");
        self.shell.respond(request).await
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let response = self.send(method, path, body).await;
        let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (response.status().as_u16(), body)
    }

    async fn ok(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (status, body) = self.call(method, path, body).await;
        assert!((200..300).contains(&status), "{method} {path}: {body}");
        body
    }

    fn asked(&self, from: &str) -> Value {
        json!({
            "object": "custom:note", "record": self.record, "field": "custom:pictures", "from": from
        })
    }

    async fn add(&self, from: &str) -> (u16, Value) {
        self.call("POST", "/api/device/photos", Some(self.asked(from)))
            .await
    }

    /// Asks for the camera and goes away while it is open. Sending on what
    /// this answers lets the photo be taken.
    async fn add_and_leave(self: &Arc<Self>, from: &'static str) -> std::sync::mpsc::Sender<()> {
        let (release, hold) = std::sync::mpsc::channel();
        *self.camera.hold.lock().expect("hold") = Some(hold);
        let opened = self.camera.opened.load(Ordering::SeqCst);
        let phone = self.clone();
        let asking = tokio::spawn(async move { phone.add(from).await });
        for _ in 0..1_000 {
            if self.camera.opened.load(Ordering::SeqCst) > opened {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        asking.abort();
        let _ = asking.await;
        release
    }

    /// The refusals the notice tells of, once there are this many.
    async fn refused(&self, count: usize) -> Vec<Value> {
        let mut told = Vec::new();
        for _ in 0..300 {
            let files = self.ok("GET", "/api/device/files", None).await;
            told = files["refused"].as_array().cloned().unwrap_or_default();
            if told.len() >= count {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        told
    }

    async fn photos(&self) -> Vec<Value> {
        let record = self.ok("GET", &self.base, None).await;
        record["custom:pictures"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
}

#[tokio::test]
async fn a_photo_goes_from_the_camera_to_its_record_and_leaves_its_secrets_behind() {
    let phone = Phone::new().await;
    let offered = phone.ok("GET", "/api/device/photos", None).await;
    assert_eq!(offered, json!({"camera": true, "library": true}));
    phone.camera.next_ones([photo()]);
    let (status, added) = phone.add("camera").await;
    assert_eq!(status, 200, "{added}");
    let id = added["added"][0].as_str().expect("added");
    let held = phone.photos().await;
    assert_eq!(held.len(), 1);
    assert_eq!(
        (&held[0]["id"], &held[0]["source"], &held[0]["type"]),
        (&json!(id), &json!("camera"), &json!("image/jpeg"))
    );
    assert_eq!(
        (&held[0]["width"], &held[0]["height"]),
        (&json!(48), &json!(32))
    );
    for size in ["", "?size=preview"] {
        let path = format!("{}/files/custom:pictures/{id}{size}", phone.base);
        let shown = phone.send("GET", &path, None).await;
        assert_eq!(shown.status(), 200);
        assert_eq!(shown.headers()["content-type"], "image/jpeg");
        assert_eq!(shown.headers()["cache-control"], "no-store");
        for secret in [&b"SecretCamera"[..], b"secret", b"Exif", b"ICC_PROFILE"] {
            assert!(!shown.body().windows(secret.len()).any(|at| at == secret));
        }
    }
    // Leaving the camera changes nothing.
    phone.camera.next_ones([Ok(Taken::Cancelled)]);
    let (_, left) = phone.add("camera").await;
    assert_eq!(
        left,
        json!({"cancelled": true, "added": [], "kept": [], "not_added": []})
    );
    assert_eq!(phone.photos().await.len(), 1);
}

#[tokio::test]
async fn chosen_photos_go_one_by_one_and_a_bad_one_stops_no_other() {
    let phone = Phone::new().await;
    let mut false_size = copy();
    false_size.width = 47;
    let mut hostile = copy();
    hostile.jpeg.extend_from_slice(b"PK\x03\x04");
    phone.camera.picks(vec![
        photo(),
        Ok(Taken::Unusable(Unusable::NotFetched)),
        Ok(Taken::Unusable(Unusable::TooLarge)),
        Ok(Taken::Unusable(Unusable::NotAnImage)),
        Ok(Taken::Photo(false_size)),
        Ok(Taken::Photo(hostile)),
        Err("the picker's process ended".into()),
        photo(),
    ]);
    let (status, answer) = phone.add("library").await;
    assert_eq!(status, 200, "{answer}");
    let codes: Vec<&str> = answer["not_added"]
        .as_array()
        .expect("list")
        .iter()
        .filter_map(|one| one["code"].as_str())
        .collect();
    assert_eq!(
        codes,
        [
            "photos.not_fetched",
            "photos.too_large",
            "photos.not_an_image",
            "photos.not_an_image",
            "photos.not_an_image",
            "photos.failed"
        ]
    );
    let held = phone.photos().await;
    assert_eq!(held.len(), 2);
    assert!(held.iter().all(|one| one["source"] == "library"));
    assert_eq!(*phone.camera.limits.lock().expect("limits"), [10]);
    assert_eq!(phone.camera.finished.load(Ordering::SeqCst), 1);

    // The picker never offers more than the field takes, and a field that is
    // full opens nothing.
    for expected in [10, 8] {
        phone.camera.picks((0..expected).map(|_| photo()).collect());
        let (_, answer) = phone.add("library").await;
        assert_eq!(answer["added"].as_array().map(Vec::len), Some(expected));
    }
    assert_eq!(*phone.camera.limits.lock().expect("limits"), [10, 10, 8]);
    for from in ["camera", "library"] {
        let (status, full) = phone.add(from).await;
        assert_eq!(
            (status, &full["errors"][0]["code"]),
            (400, &json!("records.too_many_files"))
        );
    }
    assert_eq!(phone.camera.opened.load(Ordering::SeqCst), 0);
    assert_eq!(phone.camera.limits.lock().expect("limits").len(), 3);
}

#[tokio::test]
async fn nothing_opens_for_what_the_member_may_not_change_or_a_page_may_not_ask() {
    let phone = Phone::new().await;
    let with = |key: &str, value: Value| {
        let mut asked = phone.asked("camera");
        asked[key] = value;
        asked
    };
    for (asked, status, code) in [
        (
            with("field", json!("custom:mark")),
            404,
            "resource.unavailable",
        ),
        (with("field", json!("name")), 404, "resource.unavailable"),
        (with("record", json!("../..")), 404, "resource.unavailable"),
        (
            with("object", json!("custom:none")),
            404,
            "resource.unavailable",
        ),
        (with("from", json!("screen")), 400, "request.invalid"),
        (with("image", json!("/9j/")), 400, "request.invalid"),
        (
            with("object", json!("x".repeat(5_000))),
            400,
            "request.invalid",
        ),
        (json!([]), 400, "request.invalid"),
    ] {
        let (got, refused) = phone.call("POST", "/api/device/photos", Some(asked)).await;
        assert_eq!((got, &refused["code"]), (status, &json!(code)), "{refused}");
    }
    assert_eq!(phone.camera.opened.load(Ordering::SeqCst), 0);
    for (method, path, status) in [
        ("PUT", "/api/device/photos", 405),
        ("POST", "/api/device/files", 405),
        ("DELETE", "/api/device/files/refused/none", 404),
    ] {
        assert_eq!(phone.call(method, path, None).await.0, status);
    }
    // What the phone refuses has codes of its own, and the next try works.
    for (taken, status, code) in [
        (Ok(Taken::Denied), 403, "photos.denied"),
        (Ok(Taken::Restricted), 403, "photos.restricted"),
        (Ok(Taken::Unavailable), 503, "photos.unavailable"),
        (Err("no scene".to_owned()), 502, "photos.failed"),
    ] {
        phone.camera.next_ones([taken]);
        let (got, refused) = phone.add("camera").await;
        assert_eq!((got, &refused["code"]), (status, &json!(code)));
    }
    phone.camera.next_ones([photo()]);
    assert_eq!(phone.add("camera").await.0, 200);

    // Without a camera and a picker nothing is offered.
    let bare = phone.shell.clone().with_photos(Photos::none());
    let request = |method: &str, body: Vec<u8>| {
        Request::builder()
            .method(method)
            .uri("limiara://localhost/api/device/photos")
            .body(body)
            .expect("request")
    };
    let offered = bare.respond(request("GET", Vec::new())).await;
    assert_eq!(offered.body(), br#"{"camera":false,"library":false}"#);
    let asked = phone.asked("camera").to_string().into_bytes();
    assert_eq!(bare.respond(request("POST", asked)).await.status(), 503);
}

/// The page goes away while the camera is open, as when iOS ends the web
/// view's process, and the phone locks before the photo is taken.
#[tokio::test]
async fn a_photo_outlives_the_page_and_a_lock() {
    let phone = Arc::new(Phone::new().await);
    let (release, hold) = std::sync::mpsc::channel();
    *phone.camera.hold.lock().expect("hold") = Some(hold);
    phone.camera.next_ones([photo()]);
    let asking = {
        let phone = phone.clone();
        tokio::spawn(async move { phone.add("camera").await })
    };
    for _ in 0..1_000 {
        if phone.camera.opened.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let (status, busy) = phone.add("library").await;
    assert_eq!((status, &busy["code"]), (409, &json!("photos.busy")));
    phone.shell.controller().suspend_local().await;
    asking.abort();
    let _ = asking.await;
    let _ = release.send(());
    let mut waiting = Value::Null;
    for _ in 0..500 {
        waiting = json!({"waiting": phone.shell.controller().files_waiting()});
        if waiting["waiting"]
            .as_array()
            .is_some_and(|of| !of.is_empty())
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(waiting["waiting"][0]["record"], json!(phone.record));
    assert_eq!(waiting["waiting"][0]["kind"], "photo");
    phone.shell.controller().resume_local().await;
    for _ in 0..500 {
        if !phone.photos().await.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(phone.photos().await.len(), 1);
    let none = phone.ok("GET", "/api/device/files", None).await;
    assert_eq!(none, json!({"waiting": [], "refused": []}));
}

/// The page is gone and the record too: the notice tells of the photo, once.
#[tokio::test]
async fn a_photo_refused_after_its_page_went_is_told_of_until_it_is_seen() {
    let phone = Arc::new(Phone::new().await);
    phone.camera.next_ones([photo()]);
    let release = phone.add_and_leave("camera").await;
    let gone = format!("{}?expected_version=1", phone.base);
    phone.ok("DELETE", &gone, None).await;
    let _ = release.send(());
    let told = phone.refused(1).await;
    assert_eq!(told.len(), 1);
    assert_eq!(
        (&told[0]["record"], &told[0]["field"], &told[0]["kind"]),
        (
            &json!(phone.record),
            &json!("custom:pictures"),
            &json!("photo")
        )
    );
    assert_eq!(told[0]["code"], "resource.unavailable");
    assert!(told[0]["at"].is_string());
    let seen = format!(
        "/api/device/files/refused/{}",
        told[0]["file"].as_str().expect("id")
    );
    phone.ok("DELETE", &seen, None).await;
    let none = phone.ok("GET", "/api/device/files", None).await;
    assert_eq!(none, json!({"waiting": [], "refused": []}));
}

/// The workspace closed while the camera was open: told once it is open
/// again, and not in another one.
#[tokio::test]
async fn a_photo_whose_workspace_closed_is_told_of_when_it_opens() {
    let phone = Arc::new(Phone::new().await);
    phone.camera.next_ones([photo()]);
    let release = phone.add_and_leave("camera").await;
    phone.shell.controller().close_local().await;
    let _ = release.send(());
    // The camera is free again once the photo is dealt with.
    for _ in 0..500 {
        if phone.add("camera").await.1["code"] != "photos.busy" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let other = json!({"name": "Another", "owner_name": "Ada"});
    phone.ok("POST", "/api/device/local", Some(other)).await;
    assert!(phone.refused(0).await.is_empty(), "not this one's");
    let first = format!("/api/device/local/{}", phone.workspace);
    phone.shell.controller().close_local().await;
    phone.ok("POST", &first, None).await;
    let told = phone.refused(1).await;
    assert_eq!(told.len(), 1);
    assert_eq!(told[0]["code"], "storage.workspace_locked");
}

/// The notice stays until the member hides it, also when the app is closed
/// meanwhile, and does not come back after that.
#[tokio::test]
async fn what_was_lost_is_told_of_after_the_app_was_closed() {
    let mut phone = Phone::new().await;
    phone
        .camera
        .next_ones([Ok(Taken::Unusable(Unusable::TooLarge))]);
    phone.add("camera").await;
    let told = phone.refused(1).await;
    assert_eq!(told.len(), 1);
    phone.restart().await;
    assert_eq!(phone.refused(1).await, told);
    let seen = format!(
        "/api/device/files/refused/{}",
        told[0]["file"].as_str().expect("id")
    );
    phone.ok("DELETE", &seen, None).await;
    phone.restart().await;
    assert!(phone.refused(0).await.is_empty());
}

/// Which images were refused leaves the phone in a backup alone, sealed as
/// the rest of the workspace is, and is told of where that is restored. The
/// readable export has none of it.
#[tokio::test]
async fn what_was_lost_leaves_the_phone_in_a_sealed_backup_only() {
    let mut phone = Phone::new().await;
    phone
        .camera
        .next_ones([Ok(Taken::Unusable(Unusable::TooLarge))]);
    phone.add("camera").await;
    let told = phone.refused(1).await;
    assert_eq!(told.len(), 1);
    // Written before anything is copied.
    phone.restart().await;
    let file = told[0]["file"].as_str().expect("id");
    let exports = tempfile::tempdir().expect("dir");
    let controller = phone.shell.controller().clone();
    let readable = controller.export_readable(exports.path()).await;
    let readable = std::fs::read(readable.expect("export")).expect("read");
    let backup = controller.export_backup(exports.path()).await;
    let backup = backup.expect("backup");
    let sealed = std::fs::read(&backup.path).expect("read");
    let holds = |bytes: &[u8], text: &str| {
        let text = text.as_bytes();
        bytes.windows(text.len()).any(|at| at == text)
    };
    // The export can be read, so that this would find it.
    assert!(holds(&readable, "Leaking tap"));
    for text in [file, "photos.too_large", "refused_files"] {
        assert!(!holds(&readable, text), "{text}");
        assert!(!holds(&sealed, text), "{text}");
    }
    controller.close_local().await;
    let workspace = phone.workspace.parse().expect("id");
    controller.delete_local(workspace).await.expect("deleted");
    let recovery = backup.recovery_key.expect("key");
    let restored = controller.restore_backup(&backup.path, Some(&recovery));
    restored.await.expect("restored");
    controller.open_local(workspace).await.expect("open");
    assert_eq!(phone.refused(1).await, told);
}

/// Refused behind a locked phone: written once it is unlocked.
#[tokio::test]
async fn what_was_lost_behind_a_lock_is_kept_after_it() {
    let mut phone = Phone::new().await;
    phone
        .camera
        .next_ones([Ok(Taken::Unusable(Unusable::NotFetched))]);
    let place = phone.asked("camera");
    let place = phone
        .shell
        .controller()
        .photo_place(
            place["object"].as_str().expect("object"),
            place["record"].as_str().expect("record"),
            place["field"].as_str().expect("field"),
        )
        .await
        .expect("place");
    phone.shell.controller().suspend_local().await;
    let file = phone
        .shell
        .controller()
        .photo_lost(&place, "photos.not_fetched");
    phone.shell.controller().resume_local().await;
    assert_eq!(phone.refused(1).await.len(), 1);
    phone.restart().await;
    let told = phone.refused(1).await;
    assert_eq!(told.len(), 1);
    assert_eq!(told[0]["file"], json!(file));
}

/// Each photo that is not added has one id, in the answer and in the notice:
/// the page that heard the answer says so by it.
#[tokio::test]
async fn what_the_page_is_told_and_what_the_notice_tells_are_the_same() {
    let phone = Arc::new(Phone::new().await);
    let bad = || {
        vec![
            photo(),
            Ok(Taken::Unusable(Unusable::NotFetched)),
            Err("the picker's process ended".into()),
        ]
    };
    phone.camera.picks(bad());
    let (_, answer) = phone.add("library").await;
    let lost = answer["not_added"].as_array().expect("list").clone();
    let told = phone.refused(2).await;
    let of = |all: &[Value]| -> Vec<(Value, Value)> {
        all.iter()
            .map(|one| (one["file"].clone(), one["code"].clone()))
            .collect()
    };
    assert_eq!(of(&lost), of(&told));
    assert_eq!(told[0]["code"], "photos.not_fetched");
    assert_eq!(told[1]["code"], "photos.failed");
    for one in &lost {
        let seen = format!(
            "/api/device/files/refused/{}",
            one["file"].as_str().expect("id")
        );
        phone.ok("DELETE", &seen, None).await;
    }
    assert!(phone.refused(0).await.is_empty());
    assert_eq!(phone.photos().await.len(), 1);

    // Nobody heard it: each is told of, and nothing else is.
    phone.camera.picks(bad());
    let (release, hold) = std::sync::mpsc::channel();
    *phone.camera.hold.lock().expect("hold") = Some(hold);
    let asking = {
        let phone = phone.clone();
        tokio::spawn(async move { phone.add("library").await })
    };
    while phone.camera.limits.lock().expect("limits").len() < 2 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    asking.abort();
    let _ = asking.await;
    let _ = release.send(());
    assert_eq!(phone.refused(2).await.len(), 2);
    assert_eq!(phone.photos().await.len(), 2);
}

/// Photos that wait to be saved take their places in the field.
#[tokio::test]
async fn photos_on_their_way_leave_less_room() {
    let phone = Phone::new().await;
    phone.protection.unable.store(true, Ordering::SeqCst);
    for _ in 0..2 {
        phone.camera.picks((0..10).map(|_| photo()).collect());
        let (_, answer) = phone.add("library").await;
        // The last two find the field full.
        assert_eq!(answer["added"], json!([]), "{answer}");
        if phone.camera.limits.lock().expect("limits").len() == 2 {
            break;
        }
        // Three fewer wait, so that some room is left.
        let files = phone.ok("GET", "/api/device/files", None).await;
        assert_eq!(files["waiting"].as_array().map(Vec::len), Some(10));
        phone.camera.next_ones([photo(), photo(), photo()]);
        for _ in 0..3 {
            let (_, one) = phone.add("camera").await;
            assert_eq!(one["kept"].as_array().map(Vec::len), Some(1), "{one}");
        }
    }
    assert_eq!(*phone.camera.limits.lock().expect("limits"), [10, 7]);
    let (status, full) = phone.add("camera").await;
    assert_eq!(
        (status, &full["code"]),
        (409, &json!("files.too_many_waiting"))
    );
}

/// The workspace's limit counts the photos of its other records as well.
#[tokio::test]
async fn photos_on_their_way_to_other_records_leave_less_room() {
    let mut phone = Phone::new().await;
    phone.protection.unable.store(true, Ordering::SeqCst);
    assert_eq!(phone.choose_ten().await, 10);
    phone.new_record().await;
    phone.camera.next_ones([photo(), photo(), photo()]);
    for _ in 0..3 {
        phone.add("camera").await;
    }
    phone.new_record().await;
    assert_eq!(phone.choose_ten().await, 7);
    phone.new_record().await;
    phone.opens_nothing().await;
}

/// And the app's limit those of its other workspaces, though they are closed.
#[tokio::test]
async fn photos_on_their_way_in_other_workspaces_leave_less_room() {
    let mut phone = Phone::new().await;
    phone.protection.unable.store(true, Ordering::SeqCst);
    for others in 0..2 {
        if others > 0 {
            phone.new_workspace().await;
        }
        for _ in 0..2 {
            assert_eq!(phone.choose_ten().await, 10);
            phone.new_record().await;
        }
        phone.opens_nothing().await;
    }
    phone.new_workspace().await;
    phone.opens_nothing().await;
}

/// A chosen photo is the original, with its place. The copy the phone makes
/// for the app is deleted once read, but the app can end before that.
#[tokio::test]
async fn a_photo_left_by_the_picker_is_gone_after_a_launch_and_a_deleted_workspace() {
    let mut phone = Phone::new().await;
    let temporary = tempfile::tempdir().expect("dir");
    let leave = || {
        for folder in [
            "device-photos",
            ".com.apple.Foundation.NSItemProvider.gKZ91u",
            "TemporaryItems/.com.apple.Foundation.NSItemProvider.MsamKX",
        ] {
            let folder = temporary.path().join(folder);
            std::fs::create_dir_all(&folder).expect("folder");
            std::fs::write(folder.join("IMG_0001.HEIC"), "a photo").expect("photo");
        }
        // Not the picker's: an export on its way out, and a file of iOS's.
        std::fs::create_dir_all(temporary.path().join("exports")).expect("folder");
        std::fs::write(temporary.path().join("exports/report.csv"), "").expect("export");
        std::fs::write(temporary.path().join("com.apple.else"), "").expect("file");
        std::fs::write(temporary.path().join("TemporaryItems/else"), "").expect("file");
    };
    let left = || {
        let folders = [
            temporary.path().to_owned(),
            temporary.path().join("TemporaryItems"),
        ];
        let mut names: Vec<String> = folders
            .iter()
            .flat_map(|folder| std::fs::read_dir(folder).expect("read"))
            .map(|entry| entry.expect("entry").file_name().to_string_lossy().into())
            .collect();
        names.sort();
        names
    };
    let kept = ["TemporaryItems", "com.apple.else", "else", "exports"];
    leave();
    phone.shell.controller().shut_down().await;
    phone.shell = Phone::start(
        phone.directory.path(),
        &phone.kept,
        &phone.camera,
        &phone.protection,
    )
    .with_photos(Photos::new(Some(phone.camera.clone())).clearing(temporary.path().to_owned()))
    .with_owner_check(Arc::new(Owner));
    assert_eq!(left(), kept);
    leave();
    let delete = format!("/api/device/local/{}", phone.workspace);
    phone.ok("DELETE", &delete, None).await;
    assert_eq!(left(), kept);
}

/// Deleting a workspace while the picker is open leaves what the picker is
/// writing or the plugin reading; it goes when the pick ends.
#[tokio::test]
async fn copies_are_not_cleared_under_an_open_picker_but_once_it_ends() {
    let mut phone = Phone::new().await;
    let temporary = tempfile::tempdir().expect("dir");
    phone.shell.controller().shut_down().await;
    phone.shell = Phone::start(
        phone.directory.path(),
        &phone.kept,
        &phone.camera,
        &phone.protection,
    )
    .with_photos(Photos::new(Some(phone.camera.clone())).clearing(temporary.path().to_owned()))
    .with_owner_check(Arc::new(Owner));
    let open = format!("/api/device/local/{}", phone.workspace);
    phone.ok("POST", &open, None).await;
    let phone = Arc::new(phone);
    let release = phone.add_and_leave("camera").await;
    let copies = [
        temporary.path().join("device-photos"),
        temporary
            .path()
            .join("TemporaryItems/.com.apple.Foundation.NSItemProvider.MsamKX"),
    ];
    for copy in &copies {
        std::fs::create_dir_all(copy).expect("folder");
        std::fs::write(copy.join("IMG_0001.HEIC"), "a photo").expect("photo");
    }
    phone.ok("DELETE", &open, None).await;
    assert!(copies.iter().all(|copy| copy.exists()), "still in use");
    release.send(()).expect("the camera is open");
    for _ in 0..500 {
        if !copies.iter().any(|copy| copy.exists()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(!copies.iter().any(|copy| copy.exists()), "the pick ended");
}

#[tokio::test]
async fn a_signature_is_drawn_again_by_the_app() {
    let phone = Phone::new().await;
    // One black pixel beside a clear one, as a canvas writes it.
    let drawn = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAAD0lEQVR4nGNgYGD4D8QMAAUEAQCwBUiSAAAAAElFTkSuQmCC";
    let path = format!("{}/files/custom:mark", phone.base);
    let (status, refused) = phone
        .call(
            "POST",
            &path,
            Some(json!({"image": "PHN2Zy8+", "signer": "Maria"})),
        )
        .await;
    assert_eq!(
        (status, &refused["errors"][0]["code"]),
        (400, &json!("files.image_invalid"))
    );
    let signed = phone
        .ok(
            "POST",
            &path,
            Some(json!({"image": drawn, "signer": "Maria"})),
        )
        .await;
    let shown = phone
        .send(
            "GET",
            &format!("{path}/{}", signed["id"].as_str().expect("id")),
            None,
        )
        .await;
    assert_eq!(shown.headers()["content-type"], "image/png");
    // Eight bits of grey, whatever was sent.
    assert_eq!(&shown.body()[24..26], &[8, 0]);
}

/// The check CI asks a debug phone build for, with this camera in place of
/// the simulator's.
#[tokio::test]
async fn the_check_in_ci_takes_a_photo_as_the_page_would() {
    use device_shell::probe::{simulate_photo_if_asked, PHOTO_FILE};
    let phone = Phone::new().await;
    phone.shell.controller().close_local().await;
    let asked = tempfile::tempdir().expect("dir");
    assert_eq!(
        simulate_photo_if_asked(&phone.shell, asked.path()).await,
        None
    );
    std::fs::write(asked.path().join(PHOTO_FILE), "").expect("asked");
    phone.camera.next_ones([photo()]);
    // This one lies on its side, which the phone's own never does.
    let line = simulate_photo_if_asked(&phone.shell, asked.path()).await;
    let line = line.expect("line");
    assert_eq!(
        line,
        "the simulated photo failed: the photo is Some(48) by Some(32)"
    );
    assert!(!asked.path().join(PHOTO_FILE).exists());
    // Upright, it is stored and shown.
    std::fs::write(asked.path().join(PHOTO_FILE), "").expect("asked");
    let mut upright = copy();
    for picture in [&mut upright.jpeg, &mut upright.preview] {
        let frame = picture
            .windows(5)
            .position(|at| at == [0xFF, 0xC0, 0, 17, 8])
            .expect("frame");
        picture[frame + 5..frame + 9].copy_from_slice(&[0, 48, 0, 32]);
    }
    (upright.width, upright.height) = (32, 48);
    phone.camera.next_ones([Ok(Taken::Photo(upright))]);
    let line = simulate_photo_if_asked(&phone.shell, asked.path()).await;
    let line = line.expect("line");
    assert!(
        line.starts_with("simulated a photo: 32 by 48 in ") && line.ends_with("no metadata"),
        "{line}"
    );
}
