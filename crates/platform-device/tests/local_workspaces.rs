//! Local workspaces in the controller (ADR 0024, "Standalone workspaces"):
//! created, listed, reopened after a restart and deleted, in their own
//! directory with their own keys and list, apart from a synced replica's.

use async_trait::async_trait;
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, LocalError, LocalKeyStore, LocalWorkspace,
    LocalWorkspaces, MemoryLocalKeys, MemoryLocalWorkspaces, MemoryVault, PendingRedirect, Phase,
    ProfileMember, ProfileWorkspace, Redirects, Services, SessionVault, SignInError, StoredSession,
    VaultError,
};
use platform_device::assistant::errors::AssistantCode;
use platform_device::assistant::{AssistantRequest, Operation};
use platform_device::backup::{
    BackupKeyStore, MemoryBackupKeys, MemorySharedBackupKeys, SharedBackupKeys, StoredBackupKey,
};
use platform_device::capabilities::PluginDeclaration;
use platform_device::{DatabaseKey, DatabaseKeys, KeyError, MemoryKeys};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::future::Future as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

/// A browser whose member signs in the moment it opens, once `on` is set:
/// it answers the redirect the server would send.
#[derive(Default)]
struct SigningIn {
    on: std::sync::atomic::AtomicBool,
    redirect: Mutex<Option<tokio::sync::oneshot::Sender<url::Url>>>,
}

impl Browser for SigningIn {
    fn open(&self, url: &str) -> Result<(), String> {
        if !self.on.load(std::sync::atomic::Ordering::SeqCst) {
            return NoBrowser.open(url);
        }
        let login = url::Url::parse(url).expect("url");
        let asked = |name: &str| {
            let mut pairs = login.query_pairs();
            pairs.find(|(key, _)| key == name).expect("asked").1
        };
        let mut back = url::Url::parse(&asked("redirect_uri")).expect("redirect");
        back.query_pairs_mut()
            .append_pair("code", "once")
            .append_pair("state", &asked("state"));
        let waiting = self.redirect.lock().expect("redirect").take();
        waiting.expect("prepared").send(back).expect("sent");
        Ok(())
    }
}

#[async_trait]
impl Redirects for SigningIn {
    async fn prepare(&self) -> Result<PendingRedirect, String> {
        let (sender, redirect) = tokio::sync::oneshot::channel();
        *self.redirect.lock().expect("redirect") = Some(sender);
        Ok(Box::pin(async move {
            redirect.await.map_err(|error| error.to_string())
        }))
    }
}

/// Keys that remember which workspaces they hold one for.
#[derive(Default)]
struct HeldKeys {
    inner: MemoryKeys,
    held: Mutex<BTreeSet<Uuid>>,
}

impl HeldKeys {
    fn holds(&self, workspace: Uuid) -> bool {
        self.held.lock().expect("held").contains(&workspace)
    }

    fn none(&self) -> bool {
        self.held.lock().expect("held").is_empty()
    }
}

#[async_trait]
impl DatabaseKeys for HeldKeys {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        self.held.lock().expect("held").insert(tenant_id);
        self.inner.key(tenant_id).await
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        self.held.lock().expect("held").remove(&tenant_id);
        self.inner.destroy(tenant_id).await
    }
}

/// Where a test ends the app: the first call to come to the chosen step
/// goes no further.
#[derive(Default)]
struct Stop {
    step: Mutex<Option<&'static str>>,
    reached: tokio::sync::Notify,
    /// The keystore does not answer for the local keys it is asked for.
    no_keys: std::sync::atomic::AtomicBool,
}

impl Stop {
    async fn at(&self, step: &str) {
        let stops = {
            let mut chosen = self.step.lock().expect("step");
            let stops = *chosen == Some(step);
            if stops {
                *chosen = None;
            }
            stops
        };
        if stops {
            self.reached.notify_one();
            std::future::pending::<()>().await;
        }
    }
}

/// One of the phone's keychain entries, where the app may be ended.
struct Stopping<T>(Arc<T>, Arc<Stop>);

#[async_trait]
impl SessionVault for Stopping<MemoryVault> {
    async fn load(&self) -> Result<Option<StoredSession>, VaultError> {
        self.0.load().await
    }

    async fn save(&self, session: &StoredSession) -> Result<(), VaultError> {
        self.0.save(session).await?;
        self.1.at("after the session was saved").await;
        Ok(())
    }

    async fn delete(&self) -> Result<(), VaultError> {
        self.1.at("before the session goes").await;
        self.0.delete().await?;
        self.1.at("after the session went").await;
        Ok(())
    }
}

#[async_trait]
impl DatabaseKeys for Stopping<HeldKeys> {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        self.0.key(tenant_id).await
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        self.1.at("before the key goes").await;
        self.0.destroy(tenant_id).await
    }
}

#[async_trait]
impl LocalKeyStore for Stopping<MemoryLocalKeys> {
    async fn create(&self, workspace: Uuid) -> Result<(), KeyError> {
        self.1.at("before the key").await;
        self.0.create(workspace).await?;
        self.1.at("after the key").await;
        Ok(())
    }

    async fn existing(&self, workspace: Uuid) -> Result<Option<DatabaseKey>, KeyError> {
        if self.1.no_keys.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KeyError::Unavailable);
        }
        self.0.existing(workspace).await
    }

    async fn destroy(&self, workspace: Uuid) -> Result<(), KeyError> {
        self.0.destroy(workspace).await
    }
}

#[async_trait]
impl LocalWorkspaces for Stopping<FlakyList> {
    async fn load(&self) -> Result<Vec<LocalWorkspace>, VaultError> {
        self.0.load().await
    }

    async fn save(&self, workspaces: &[LocalWorkspace]) -> Result<(), VaultError> {
        self.1.at("before the list").await;
        self.0.save(workspaces).await?;
        self.1.at("after the list").await;
        Ok(())
    }
}

/// What a phone keeps between launches: its files, its keychain entries.
struct Phone {
    stop: Arc<Stop>,
    /// The browser signs in at once instead of failing.
    signs_in: Arc<SigningIn>,
    directory: tempfile::TempDir,
    vault: Arc<MemoryVault>,
    keys: Arc<HeldKeys>,
    local_workspaces: Arc<FlakyList>,
    local_keys: Arc<MemoryLocalKeys>,
    backup_keys: Arc<FlakyBackupKeys>,
    /// Every controller launched over this phone, shut down when the test
    /// ends so no workspace file is still closing as the process exits.
    launched: std::sync::Mutex<Vec<Arc<Controller>>>,
    /// The folders automatic backups go to: the file system's, with a gate
    /// that can hold a write.
    folders: Arc<GatedFolders>,
}

/// Folders on the file system whose writes can be held, as a stalled
/// provider would hold them.
#[derive(Default)]
struct GatedFolders {
    held: std::sync::atomic::AtomicBool,
    release: tokio::sync::Notify,
}

#[async_trait]
impl platform_device::auto_backup::BackupFolders for GatedFolders {
    async fn write(
        &self,
        bookmark: &[u8],
        file: &Path,
        name: &str,
    ) -> Result<platform_device::auto_backup::FolderWrite, platform_device::auto_backup::FolderError>
    {
        if self.held.load(std::sync::atomic::Ordering::SeqCst) {
            self.release.notified().await;
        }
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

/// Backup keys whose reads can be made to fail once a key is kept.
#[derive(Default)]
struct FlakyBackupKeys {
    inner: MemoryBackupKeys,
    refuse_reads_after_put: std::sync::atomic::AtomicBool,
    put: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl BackupKeyStore for FlakyBackupKeys {
    async fn get(&self, workspace: Uuid) -> Result<Option<StoredBackupKey>, KeyError> {
        use std::sync::atomic::Ordering::SeqCst;
        if self.refuse_reads_after_put.load(SeqCst) && self.put.load(SeqCst) {
            return Err(KeyError::Unavailable);
        }
        self.inner.get(workspace).await
    }

    async fn put(&self, workspace: Uuid, key: &StoredBackupKey) -> Result<(), KeyError> {
        self.inner.put(workspace, key).await?;
        self.put.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError> {
        self.inner.find(key_id).await
    }

    async fn forget(&self, workspace: Uuid) -> Result<(), KeyError> {
        self.inner.forget(workspace).await
    }

    fn shared(&self) -> Option<Arc<dyn SharedBackupKeys>> {
        self.inner.shared()
    }
}

/// The local list, with saves that can be made to fail.
#[derive(Default)]
struct FlakyList {
    inner: MemoryLocalWorkspaces,
    refuse_saves: std::sync::atomic::AtomicBool,
    refuse_loads: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl LocalWorkspaces for FlakyList {
    async fn load(&self) -> Result<Vec<LocalWorkspace>, VaultError> {
        if self.refuse_loads.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(VaultError("the keychain refused".into()));
        }
        self.inner.load().await
    }

    async fn save(&self, workspaces: &[LocalWorkspace]) -> Result<(), VaultError> {
        if self.refuse_saves.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(VaultError("the keychain refused".into()));
        }
        // A slow keychain, so concurrent calls overlap.
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        self.inner.save(workspaces).await
    }
}

impl Phone {
    fn new() -> Self {
        Self {
            stop: Arc::default(),
            signs_in: Arc::default(),
            directory: tempfile::tempdir().expect("dir"),
            vault: Arc::new(MemoryVault::default()),
            keys: Arc::new(HeldKeys::default()),
            local_workspaces: Arc::new(FlakyList::default()),
            local_keys: Arc::new(MemoryLocalKeys::default()),
            backup_keys: Arc::new(FlakyBackupKeys::default()),
            launched: std::sync::Mutex::new(Vec::new()),
            folders: Arc::new(GatedFolders::default()),
        }
    }

    /// The test is over: every controller launched here closes its files.
    async fn shut_down(&self) {
        let launched = std::mem::take(&mut *self.launched.lock().expect("launched"));
        for controller in launched {
            controller.shut_down().await;
        }
    }

    /// Waits until nothing has a local workspace's file open. A phone that
    /// ends the app ends its threads too. Here the thread of a database call
    /// given up in the middle goes on for a moment, and at its end removes
    /// the journal by name: the next launch's, if that has made one by then.
    /// Only Linux lists the open files; elsewhere it is given a moment.
    async fn writes_ended(&self) {
        if !cfg!(target_os = "linux") {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            return;
        }
        let local = self.directory.path().canonicalize().expect("directory");
        let local = local.join("local");
        let writing = || {
            std::fs::read_dir("/proc/self/fd")
                .expect("open files")
                .filter_map(Result::ok)
                .filter_map(|file| std::fs::read_link(file.path()).ok())
                .any(|file| file.starts_with(&local))
        };
        for _ in 0..2_000 {
            if !writing() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        panic!("a workspace's file is still open");
    }

    /// The app launched: a new controller over what the phone kept.
    async fn launch(&self) -> Arc<Controller> {
        let controller = Controller::new(
            self.directory.path(),
            AppSettings {
                redirect_uri: "http://127.0.0.1:47185/callback".into(),
                device_name: "Test".into(),
                platform: "ios".into(),
            },
            Services {
                vault: Arc::new(Stopping(self.vault.clone(), self.stop.clone())),
                keys: Arc::new(Stopping(self.keys.clone(), self.stop.clone())),
                local_workspaces: Arc::new(Stopping(
                    self.local_workspaces.clone(),
                    self.stop.clone(),
                )),
                local_keys: Arc::new(Stopping(self.local_keys.clone(), self.stop.clone())),
                backup_keys: self.backup_keys.clone(),
                backup_folders: self.folders.clone(),
                browser: self.signs_in.clone(),
                redirects: self.signs_in.clone(),
            },
        );
        controller.resume().await;
        self.launched
            .lock()
            .expect("launched")
            .push(controller.clone());
        controller
    }

    fn files_in(&self, directory: &Path, workspace: Uuid) -> Vec<PathBuf> {
        let workspace = workspace.as_hyphenated().to_string();
        std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .filter(|path| path.is_file() && path.to_string_lossy().contains(&workspace))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn local_files(&self, workspace: Uuid) -> Vec<PathBuf> {
        self.files_in(&self.directory.path().join("local"), workspace)
    }
}

async fn call(
    controller: &Controller,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let bridge = controller.bridge().expect("a workspace is open");
    call_bridge(&bridge, method, path, body).await
}

async fn call_bridge(
    bridge: &platform_device::Bridge,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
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
    let value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, value)
}

async fn define_and_save(controller: &Controller, workspace: Uuid) -> String {
    let base = format!("/api/v1/workspaces/{workspace}");
    let (status, body) = call(
        controller,
        "POST",
        &format!("{base}/objects"),
        Some(json!({"name": "note", "label": "Note", "plural_label": "Notes"})),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    let (status, body) = call(
        controller,
        "POST",
        &format!("{base}/objects/custom:note/records"),
        Some(json!({"name": "Call the plumber"})),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    body["id"].as_str().expect("id").to_owned()
}

fn stored(workspace: Uuid) -> StoredSession {
    StoredSession {
        // Never reached: the replica opens offline.
        server: "http://127.0.0.1:1".into(),
        refresh_token: "refresh".into(),
        offline_limit_seconds: 3_600,
        profile: DeviceProfile {
            device_id: Uuid::now_v7(),
            member: ProfileMember {
                id: Uuid::now_v7(),
                display_name: "Grace Hopper".into(),
                email: None,
                permissions: BTreeSet::new(),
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
        ways_from_here: false,
    }
}

#[tokio::test]
async fn a_local_workspace_is_created_kept_and_reopened_after_a_restart() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("  My notebook ", "Ada Lovelace")
        .await
        .expect("created");
    assert_eq!(created.name, "My notebook");
    assert_eq!(created.owner_name, "Ada Lovelace");

    let status = controller.status().await;
    assert_eq!(status.phase, Phase::Local);
    assert_eq!(status.workspace.as_deref(), Some("My notebook"));
    assert_eq!(status.member.as_deref(), Some("Ada Lovelace"));
    assert_eq!(status.server, None);
    // The app's bar deletes the open workspace by this id.
    assert_eq!(status.local_id, Some(created.id));

    let (_, workspaces) = call(&controller, "GET", "/api/v1/workspaces", None).await;
    assert_eq!(workspaces["data"][0]["id"], json!(created.id));
    assert_eq!(workspaces["data"][0]["mode"], "local");
    let id = define_and_save(&controller, created.id).await;

    // Its own directory and its own keys; nothing in the replica's.
    assert!(!phone.local_files(created.id).is_empty());
    assert!(phone
        .files_in(phone.directory.path(), created.id)
        .is_empty());
    assert!(phone.local_keys.holds(created.id));
    assert!(phone.keys.none(), "the replica's keys were used");

    // The app closes and starts again: the workspace is listed, and its
    // records are where they were.
    controller.close_local().await;
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    assert!(controller.bridge().is_none());
    drop(controller);
    let controller = phone.launch().await;
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    assert_eq!(
        controller.local_workspaces().await.expect("list"),
        vec![created.clone()]
    );
    controller.open_local(created.id).await.expect("opened");
    let (status, record) = call(
        &controller,
        "GET",
        &format!(
            "/api/v1/workspaces/{}/objects/custom:note/records/{id}",
            created.id
        ),
        None,
    )
    .await;
    assert_eq!(status, 200, "{record}");
    assert_eq!(record["name"], "Call the plumber");
    assert_eq!(record["owner"]["name"], "Ada Lovelace");
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn a_local_workspace_has_no_assistant() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let assistant = controller
        .grant(&PluginDeclaration::new("siri", &["device.assistant"]).expect("declared"))
        .assistant()
        .expect("granted");
    controller
        .create_local("My notebook", "Ada Lovelace")
        .await
        .expect("created");
    let refused = assistant
        .call(AssistantRequest::new(
            platform_objects::Assistant::Siri,
            true,
            Operation::Describe,
        ))
        .await
        .into_result()
        .expect_err("no assistant in a local workspace");
    assert_eq!(refused.code, AssistantCode::SignedOut);
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn one_workspace_is_open_at_a_time() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let first = controller
        .create_local("First", "Ada")
        .await
        .expect("created");
    assert_eq!(
        controller.create_local("Second", "Ada").await,
        Err(LocalError::Busy)
    );
    assert_eq!(controller.open_local(first.id).await, Err(LocalError::Busy));
    assert_eq!(
        controller.start_sign_in(&format!(
            "https://limiara.example/workspaces/{}",
            Uuid::now_v7()
        )),
        Err(SignInError::Busy)
    );
    controller.close_local().await;
    // A synced replica is open: local workspaces stay closed.
    phone
        .vault
        .save(&stored(Uuid::now_v7()))
        .await
        .expect("saved");
    let controller = phone.launch().await;
    assert_eq!(controller.status().await.phase, Phase::Ready);
    assert_eq!(controller.open_local(first.id).await, Err(LocalError::Busy));
    assert_eq!(
        controller.create_local("Second", "Ada").await,
        Err(LocalError::Busy)
    );
    controller.sign_out().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn a_sign_in_refuses_a_local_workspace_id() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("My notebook", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    let controller = phone.launch().await;
    assert_eq!(
        controller.start_sign_in(&format!("https://limiara.example/workspaces/{}", local.id)),
        Err(SignInError::LocalWorkspace)
    );
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    phone.shut_down().await;
}

#[tokio::test]
async fn sign_out_of_a_synced_workspace_leaves_local_workspaces() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("My notebook", "Ada")
        .await
        .expect("created");
    define_and_save(&controller, local.id).await;
    controller.close_local().await;

    let replica = Uuid::now_v7();
    phone.vault.save(&stored(replica)).await.expect("saved");
    let controller = phone.launch().await;
    assert_eq!(controller.status().await.phase, Phase::Ready);
    assert!(phone.keys.holds(replica));
    controller.sign_out().await;
    assert!(!phone.keys.holds(replica));
    assert!(phone.vault.load().await.expect("vault").is_none());

    // The local workspace, its key and its files are untouched.
    assert_eq!(
        phone.local_workspaces.load().await.expect("list"),
        vec![local.clone()]
    );
    assert!(phone.local_keys.holds(local.id));
    assert!(!phone.local_files(local.id).is_empty());
    controller.open_local(local.id).await.expect("opened");
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn deleting_a_local_workspace_wipes_it() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let kept = controller
        .create_local("Kept", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    let deleted = controller
        .create_local("Deleted", "Ada")
        .await
        .expect("created");
    define_and_save(&controller, deleted.id).await;

    // Deleting the open workspace closes it first.
    controller.delete_local(deleted.id).await.expect("deleted");
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    assert!(controller.bridge().is_none());
    assert!(phone.local_files(deleted.id).is_empty(), "files were left");
    assert!(!phone.local_keys.holds(deleted.id), "the key was left");
    let listed: Vec<LocalWorkspace> = controller.local_workspaces().await.expect("list");
    assert_eq!(listed, vec![kept.clone()]);
    assert!(phone.local_keys.holds(kept.id));
    assert_eq!(
        controller.delete_local(deleted.id).await,
        Err(LocalError::NotFound)
    );
    assert_eq!(
        controller.open_local(deleted.id).await,
        Err(LocalError::NotFound)
    );

    // A closed one is deleted the same way.
    controller.delete_local(kept.id).await.expect("deleted");
    assert!(phone.local_files(kept.id).is_empty());
    assert!(phone.local_keys.is_empty());
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    phone.shut_down().await;
}

#[tokio::test]
async fn names_are_checked() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    for name in ["", "   ", "tab\there", &"x".repeat(81)] {
        assert_eq!(
            controller.create_local(name, "Ada").await,
            Err(LocalError::InvalidName),
            "{name:?}"
        );
        assert_eq!(
            controller.create_local("Notebook", name).await,
            Err(LocalError::InvalidOwnerName),
            "{name:?}"
        );
    }
    assert_eq!(LocalError::InvalidName.code(), "local.name_invalid");
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    let longest = "é".repeat(80);
    controller
        .create_local(&longest, &longest)
        .await
        .expect("80 characters are allowed");
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_creates_keep_every_workspace_they_report() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let mut tasks = Vec::new();
    for index in 0..8 {
        let controller = controller.clone();
        tasks.push(tokio::spawn(async move {
            controller
                .create_local(&format!("Notebook {index}"), "Ada")
                .await
        }));
    }
    let mut created = Vec::new();
    for task in tasks {
        match task.await.expect("task") {
            Ok(workspace) => created.push(workspace),
            Err(error) => assert_eq!(error, LocalError::Busy),
        }
    }
    // One opened; the rest found it open and made nothing.
    assert_eq!(created.len(), 1, "{created:?}");
    assert_eq!(controller.local_workspaces().await.expect("list"), created);
    assert!(phone.local_keys.holds(created[0].id));
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_racing_an_open_leaves_nothing_behind() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    for _ in 0..20 {
        let local = controller
            .create_local("Racing", "Ada")
            .await
            .expect("created");
        controller.close_local().await;
        let deleting = controller.clone();
        let opening = controller.clone();
        let (deleted, opened) = tokio::join!(
            async move { deleting.delete_local(local.id).await },
            async move { opening.open_local(local.id).await },
        );
        assert_eq!(deleted, Ok(()));
        // Opened before the delete, which then closed it, or not found.
        assert!(
            matches!(opened, Ok(()) | Err(LocalError::NotFound)),
            "{opened:?}"
        );
        assert_eq!(controller.status().await.phase, Phase::SignedOut);
        assert!(controller.bridge().is_none());
        assert!(phone.local_files(local.id).is_empty(), "files were left");
        assert!(!phone.local_keys.holds(local.id), "a key was left");
        assert!(controller
            .local_workspaces()
            .await
            .expect("list")
            .is_empty());
    }
    phone.shut_down().await;
}

#[tokio::test]
async fn a_half_finished_delete_cannot_be_reopened_empty() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    define_and_save(&controller, local.id).await;
    controller.close_local().await;

    // The files and key go, but the list cannot be saved.
    phone
        .local_workspaces
        .refuse_saves
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        controller.delete_local(local.id).await,
        Err(LocalError::Storage(_))
    ));
    assert!(!phone.local_keys.holds(local.id));
    // Still listed, but it does not open as a new, empty workspace: its
    // file is gone, and so is its key.
    assert!(matches!(
        controller.open_local(local.id).await,
        Err(LocalError::Missing | LocalError::Storage(_))
    ));
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    assert!(!phone.local_keys.holds(local.id), "a key was made again");
    assert!(
        phone.local_files(local.id).is_empty(),
        "a file was made again"
    );

    // Retried once the keychain works, the delete finishes.
    phone
        .local_workspaces
        .refuse_saves
        .store(false, std::sync::atomic::Ordering::SeqCst);
    controller.delete_local(local.id).await.expect("deleted");
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    phone.shut_down().await;
}

#[tokio::test]
async fn names_cannot_hide_characters() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    for name in [
        "Notes\u{202E}fdp",
        "Zero\u{200B}width",
        "\u{2066}Isolated",
        "Soft\u{00AD}hyphen",
    ] {
        assert_eq!(
            controller.create_local(name, "Ada").await,
            Err(LocalError::InvalidName),
            "{name:?}"
        );
    }
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    phone.shut_down().await;
}

/// A phone restored without the app's files keeps its keychain: the list
/// and the key are there, the file is not. Opening must say so rather than
/// show an empty workspace under the member's name.
#[tokio::test]
async fn a_workspace_whose_files_are_gone_is_not_replaced_by_an_empty_one() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    define_and_save(&controller, local.id).await;
    controller.close_local().await;
    for file in phone.local_files(local.id) {
        std::fs::remove_file(file).expect("removed");
    }

    let controller = phone.launch().await;
    assert_eq!(
        controller.open_local(local.id).await,
        Err(LocalError::Missing)
    );
    assert_eq!(LocalError::Missing.code(), "local.files_missing");
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    assert!(controller.bridge().is_none());
    assert!(phone.local_files(local.id).is_empty(), "a file was made");

    // It can still be deleted, which takes its key.
    controller.delete_local(local.id).await.expect("deleted");
    assert!(phone.local_keys.is_empty());
    phone.shut_down().await;
}

/// A request already holding the bridge when the workspace closes reopens
/// its file; the delete that follows must still close and remove it, and
/// that bridge must reach nothing afterwards.
#[tokio::test]
async fn a_bridge_kept_past_a_delete_reaches_nothing() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let record = define_and_save(&controller, local.id).await;
    let kept = controller.bridge().expect("open");
    let path = format!(
        "/api/v1/workspaces/{}/objects/custom:note/records/{record}",
        local.id
    );
    controller.close_local().await;
    let (status, _) = call_bridge(&kept, "GET", &path, None).await;
    assert_eq!(status, 200, "a closed workspace's file stays readable");

    controller.delete_local(local.id).await.expect("deleted");
    let (status, body) = call_bridge(&kept, "GET", &path, None).await;
    assert_ne!(status, 200, "the deleted workspace answered: {body}");
    assert!(phone.local_files(local.id).is_empty(), "files were left");
    assert!(phone.local_keys.is_empty());
    phone.shut_down().await;
}

/// The platform's "start in a local workspace" setting opens the one used
/// last.
#[tokio::test]
async fn the_app_can_start_in_the_workspace_opened_last() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    assert_eq!(controller.open_recent_local().await, Ok(None));
    let first = controller
        .create_local("First", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    let second = controller
        .create_local("Second", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    controller.open_local(first.id).await.expect("opened");
    controller.close_local().await;

    let controller = phone.launch().await;
    assert_eq!(controller.open_recent_local().await, Ok(Some(first.id)));
    assert_eq!(
        controller.status().await.workspace.as_deref(),
        Some("First")
    );
    // Only while nothing is open.
    assert_eq!(controller.open_recent_local().await, Err(LocalError::Busy));
    controller.close_local().await;
    controller.open_local(second.id).await.expect("opened");
    controller.close_local().await;
    assert_eq!(controller.open_recent_local().await, Ok(Some(second.id)));
    controller.close_local().await;
    phone.shut_down().await;
}

/// When the phone locks, iOS makes files under complete protection
/// unreadable: the app closes the file and keeps the workspace open, and
/// the next request after unlocking opens the file again.
#[tokio::test]
async fn a_suspended_workspace_closes_its_file_and_reopens_once_the_phone_unlocks() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let record = define_and_save(&controller, local.id).await;
    let wal = |phone: &Phone| {
        phone
            .local_files(local.id)
            .iter()
            .any(|path| path.to_string_lossy().ends_with("-wal"))
    };
    assert!(wal(&phone), "an open file keeps its write-ahead log");
    // Whether this process holds the workspace's files open, on Linux and
    // Apple systems alike: `/dev/fd` lists its open files, compared by device
    // and file number. A remaining write-ahead log would not tell: a connection
    // closed in the middle of a query can leave one that nothing holds open.
    // Every connection holds the workspace's own file, which stays on disk.
    let open = |phone: &Phone| {
        use std::os::unix::fs::MetadataExt as _;
        let files: Vec<(u64, u64)> = phone
            .local_files(local.id)
            .iter()
            .filter_map(|path| std::fs::metadata(path).ok())
            .map(|file| (file.dev(), file.ino()))
            .collect();
        assert!(!files.is_empty(), "the workspace's file is on disk");
        std::fs::read_dir("/dev/fd")
            .expect("the open files")
            .flatten()
            .filter(|entry| std::fs::metadata(entry.path()).is_ok_and(|file| file.is_file()))
            .filter_map(|entry| std::fs::File::open(entry.path()).ok()?.metadata().ok())
            .any(|file| files.contains(&(file.dev(), file.ino())))
    };
    assert!(open(&phone), "an open workspace holds its file");

    controller.suspend_local().await;
    assert!(!open(&phone), "the file was left open");
    assert_eq!(controller.status().await.phase, Phase::Local);

    let path = format!(
        "/api/v1/workspaces/{}/objects/custom:note/records/{record}",
        local.id
    );
    // Locking: a request arriving before the files become unreadable does
    // not open them again.
    let (status, body) = call(&controller, "GET", &path, None).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["code"], "storage.workspace_locked");
    assert!(!open(&phone), "a request reopened a suspended file");
    // The workspace's features are refused the same way: an empty list
    // would read as a workspace without any.
    let features = format!("/api/v1/workspaces/{}/ui/contributions", local.id);
    let (status, body) = call(&controller, "GET", &features, None).await;
    assert_eq!(status, 409, "{body}");
    assert_eq!(body["code"], "storage.workspace_locked");

    controller.resume_local().await;
    let (status, body) = call(&controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{body}");
    controller.close_local().await;
    phone.shut_down().await;
}

/// The marks a controller gives, for the battery reports.
#[derive(Default)]
struct Marks(Mutex<Vec<(bool, &'static str)>>);

impl platform_device::marks::ActionMarks for Marks {
    fn begin(&self, action: platform_device::marks::Action) -> u64 {
        self.0.lock().expect("marks").push((true, action.name()));
        0
    }

    fn end(&self, action: platform_device::marks::Action, _mark: u64) {
        self.0.lock().expect("marks").push((false, action.name()));
    }
}

#[tokio::test]
async fn local_workspace_actions_and_locking_are_marked() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let marks = Arc::new(Marks::default());
    controller.set_marks(marks.clone());
    let created = controller
        .create_local("My notebook", "Ada")
        .await
        .expect("created");
    controller.suspend_local().await;
    controller.resume_local().await;
    controller.close_local().await;
    controller.open_local(created.id).await.expect("opened");
    controller.delete_local(created.id).await.expect("deleted");
    let marks = marks.0.lock().expect("marks").clone();
    let begun: Vec<&str> = marks
        .iter()
        .filter(|(begin, _)| *begin)
        .map(|(_, name)| *name)
        .collect();
    assert_eq!(
        begun,
        vec![
            "local_create",
            "lock",
            "unlock",
            "local_open",
            "local_delete"
        ],
        "{marks:?}"
    );
    // Each ended, and nothing names the workspace.
    for name in &begun {
        assert!(marks.contains(&(false, name)), "{name} was not ended");
    }
    phone.shut_down().await;
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn a_backup_restores_with_its_recovery_key_after_the_workspace_is_deleted() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let record = define_and_save(&controller, created.id).await;
    assert_eq!(controller.backup_key_id().await.expect("key id"), None);

    let exports = tempfile::tempdir().expect("dir");
    let first = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    let recovery = first
        .recovery_key
        .clone()
        .expect("the first backup shows its key");
    let key_id = controller
        .backup_key_id()
        .await
        .expect("key id")
        .expect("kept");
    let name = first
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .expect("name");
    assert!(name.contains(&key_id), "{name}");
    assert!(!name.contains(&created.id.to_string()) && !name.contains("Notebook"));
    // Encrypted: nothing in the file reads as the workspace.
    let bytes = std::fs::read(&first.path).expect("read");
    assert!(!contains(&bytes, b"Call the plumber"));
    assert!(!contains(&bytes, b"SQLite format 3"));
    // Later backups use the same key and show nothing.
    let second = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    assert!(second.recovery_key.is_none());
    assert_ne!(first.path, second.path);

    // Only with no workspace open.
    assert_eq!(
        controller
            .restore_backup(&first.path, Some(&recovery))
            .await
            .err(),
        Some(LocalError::Busy)
    );
    controller.close_local().await;
    // The workspace is still here.
    assert_eq!(
        controller.restore_backup(&first.path, None).await.err(),
        Some(LocalError::AlreadyHere)
    );

    controller.delete_local(created.id).await.expect("delete");
    // Deleting forgot the backup key, so the recovery key is needed.
    assert_eq!(
        controller.restore_backup(&first.path, None).await.err(),
        Some(LocalError::RecoveryKeyNeeded)
    );
    assert_eq!(
        controller
            .restore_backup(&first.path, Some("not a key"))
            .await
            .err(),
        Some(LocalError::RecoveryKeyInvalid)
    );
    let other = platform_device::backup::RecoveryKey::generate()
        .expect("key")
        .display();
    assert_eq!(
        controller
            .restore_backup(&first.path, Some(&other))
            .await
            .err(),
        Some(LocalError::NotABackup)
    );
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    assert!(!phone.local_keys.holds(created.id));

    // Typed as the member might, in lower case with spaces.
    let typed = recovery.to_lowercase().replace('-', " ");
    let restored = controller
        .restore_backup(&first.path, Some(&typed))
        .await
        .expect("restore");
    assert_eq!(restored.id, created.id);
    assert_eq!(restored.name, "Notebook");
    assert_eq!(restored.owner_id, created.owner_id);
    assert_eq!(controller.status().await.phase, Phase::SignedOut);
    controller.open_local(created.id).await.expect("open");
    let (status, body) = call(
        &controller,
        "GET",
        &format!(
            "/api/v1/workspaces/{}/objects/custom:note/records/{record}",
            created.id
        ),
        None,
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["name"], "Call the plumber");
    // Its later backups continue under the same recovery key.
    assert_eq!(
        controller.backup_key_id().await.expect("key id"),
        Some(key_id)
    );
    let later = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    assert!(later.recovery_key.is_none());
    phone.shut_down().await;
}

#[tokio::test]
async fn a_device_holding_the_backup_key_restores_without_the_recovery_key() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");

    // Another phone whose keychain holds the backup key, as iCloud
    // Keychain would make it, and not the workspace.
    let mut other = Phone::new();
    other.backup_keys = phone.backup_keys.clone();
    let elsewhere = other.launch().await;
    let restored = elsewhere
        .restore_backup(&backup.path, None)
        .await
        .expect("restore");
    assert_eq!(restored.id, created.id);

    // Renamed, the file no longer says which key it needs.
    let renamed = exports.path().join("Notebook.workspace-backup");
    std::fs::copy(&backup.path, &renamed).expect("copy");
    let third = Phone {
        backup_keys: phone.backup_keys.clone(),
        ..Phone::new()
    };
    assert_eq!(
        third
            .launch()
            .await
            .restore_backup(&renamed, None)
            .await
            .err(),
        Some(LocalError::RecoveryKeyNeeded)
    );
    // Not a backup at all.
    let text = exports.path().join("notes.txt");
    std::fs::write(&text, "hello").expect("write");
    let fourth = Phone::new().launch().await;
    let key = platform_device::backup::RecoveryKey::generate()
        .expect("key")
        .display();
    assert_eq!(
        fourth.restore_backup(&text, Some(&key)).await.err(),
        Some(LocalError::NotABackup)
    );
    assert!(fourth.local_workspaces().await.expect("list").is_empty());
    phone.shut_down().await;
    other.shut_down().await;
    third.shut_down().await;
    fourth.shut_down().await;
}

impl Phone {
    /// A phone whose backup keys can also go to `shared`, the store the
    /// member's other devices share.
    fn sharing(shared: Arc<dyn SharedBackupKeys>) -> Self {
        Self {
            backup_keys: Arc::new(FlakyBackupKeys {
                inner: MemoryBackupKeys::with_shared(shared),
                ..FlakyBackupKeys::default()
            }),
            ..Phone::new()
        }
    }
}

#[tokio::test]
async fn a_shared_backup_key_restores_on_the_members_other_device_until_it_is_unshared() {
    let shared = Arc::new(MemorySharedBackupKeys::default());
    let phone = Phone::sharing(shared.clone());
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    assert_eq!(controller.key_sharing().await, Ok(Some(false)));
    // There is no key to share before the first backup makes one.
    assert_eq!(
        controller.share_backup_key(created.id, true).await,
        Err(LocalError::RecoveryKeyFirst)
    );
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    let recovery = backup.recovery_key.clone().expect("the first recovery key");
    let key_id = controller
        .backup_key_id()
        .await
        .expect("id")
        .expect("a key");
    assert!(shared.ids().is_empty(), "nothing is shared until asked");
    // Only the workspace the owner check was asked about.
    assert_eq!(
        controller.share_backup_key(Uuid::now_v7(), true).await,
        Err(LocalError::NotOpen)
    );
    assert!(shared.ids().is_empty());
    assert_eq!(
        controller.share_backup_key(created.id, true).await,
        Ok(true)
    );
    assert_eq!(shared.ids(), vec![key_id.clone()]);
    assert_eq!(controller.key_sharing().await, Ok(Some(true)));

    // The member's other device restores without the recovery key, and
    // says the key is shared.
    let other = Phone::sharing(shared.clone());
    let elsewhere = other.launch().await;
    let restored = elsewhere
        .restore_backup(&backup.path, None)
        .await
        .expect("restore");
    assert_eq!(restored.id, created.id);
    elsewhere.open_local(created.id).await.expect("open");
    assert_eq!(elsewhere.key_sharing().await, Ok(Some(true)));
    // A device without the shared store still needs the recovery key,
    // and cannot share.
    let lone = Phone::new();
    let alone = lone.launch().await;
    assert_eq!(
        alone.restore_backup(&backup.path, None).await.err(),
        Some(LocalError::RecoveryKeyNeeded)
    );
    let scratch = alone.create_local("Scratch", "Ada").await.expect("create");
    assert_eq!(alone.key_sharing().await, Ok(None));
    assert_eq!(
        alone.share_backup_key(scratch.id, true).await,
        Err(LocalError::KeySharingUnavailable)
    );
    // Restored with the recovery key, a device sharing the store still
    // says the key is there, since it is.
    let typed = Phone::sharing(shared.clone());
    let by_hand = typed.launch().await;
    by_hand
        .restore_backup(&backup.path, Some(&recovery))
        .await
        .expect("restore");
    by_hand.open_local(created.id).await.expect("open");
    assert_eq!(by_hand.key_sharing().await, Ok(Some(true)));

    // A new recovery key replaces the shared one; the old key is no
    // longer found there, and the devices still on it say so.
    controller.new_recovery_key().await.expect("new key");
    let new_id = controller
        .backup_key_id()
        .await
        .expect("id")
        .expect("a key");
    assert_ne!(new_id, key_id);
    assert_eq!(shared.ids(), vec![new_id.clone()]);
    assert_eq!(controller.key_sharing().await, Ok(Some(true)));
    assert_eq!(elsewhere.key_sharing().await, Ok(Some(false)));

    // Turned off, the key is removed from the shared store.
    assert_eq!(
        controller.share_backup_key(created.id, false).await,
        Ok(false)
    );
    assert!(shared.ids().is_empty());
    assert_eq!(controller.key_sharing().await, Ok(Some(false)));
    let third = Phone::sharing(shared.clone());
    let newer = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    assert_eq!(
        third
            .launch()
            .await
            .restore_backup(&newer.path, None)
            .await
            .err(),
        Some(LocalError::RecoveryKeyNeeded)
    );

    // Deleting a workspace whose key is shared removes it from there too.
    assert_eq!(
        controller.share_backup_key(created.id, true).await,
        Ok(true)
    );
    assert_eq!(shared.ids(), vec![new_id]);
    controller.delete_local(created.id).await.expect("delete");
    assert!(shared.ids().is_empty());
    phone.shut_down().await;
    other.shut_down().await;
    lone.shut_down().await;
    typed.shut_down().await;
    third.shut_down().await;
}

/// A shared store whose writes, or the removal of one key, can be made to
/// fail.
#[derive(Default)]
struct RefusingShared {
    inner: MemorySharedBackupKeys,
    refuse_puts: std::sync::atomic::AtomicBool,
    refuse_removing: std::sync::Mutex<Option<String>>,
    refuse_finds: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl SharedBackupKeys for RefusingShared {
    async fn put(&self, key: &platform_device::backup::BackupKey) -> Result<(), KeyError> {
        if self.refuse_puts.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KeyError::Unavailable);
        }
        self.inner.put(key).await
    }

    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError> {
        if self.refuse_finds.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KeyError::Unavailable);
        }
        self.inner.find(key_id).await
    }

    async fn remove(&self, key_id: &str) -> Result<(), KeyError> {
        if self.refuse_removing.lock().expect("refusing").as_deref() == Some(key_id) {
            return Err(KeyError::Unavailable);
        }
        self.inner.remove(key_id).await
    }
}

#[tokio::test]
async fn a_shared_store_that_cannot_be_read_still_lets_the_recovery_key_restore() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    let recovery = backup.recovery_key.clone().expect("the first recovery key");

    // Another device whose iCloud Keychain cannot be read: it asks for the
    // recovery key, as if the key were not there, and restores with it.
    let shared = Arc::new(RefusingShared::default());
    shared
        .refuse_finds
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let other = Phone::sharing(shared);
    let elsewhere = other.launch().await;
    assert_eq!(
        elsewhere.restore_backup(&backup.path, None).await.err(),
        Some(LocalError::RecoveryKeyNeeded)
    );
    elsewhere
        .restore_backup(&backup.path, Some(&recovery))
        .await
        .expect("restore with the recovery key");
    phone.shut_down().await;
    other.shut_down().await;
}

#[tokio::test]
async fn a_new_recovery_key_the_shared_store_refuses_changes_nothing() {
    use std::sync::atomic::Ordering::SeqCst;
    let shared = Arc::new(RefusingShared::default());
    let phone = Phone::sharing(shared.clone());
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    let key_id = controller
        .backup_key_id()
        .await
        .expect("id")
        .expect("a key");
    assert_eq!(
        controller.share_backup_key(created.id, true).await,
        Ok(true)
    );

    // The new key cannot be kept there: no recovery key is shown, and the
    // device and the store keep the old key.
    shared.refuse_puts.store(true, SeqCst);
    assert!(matches!(
        controller.new_recovery_key().await,
        Err(LocalError::Storage(_))
    ));
    assert_eq!(controller.backup_key_id().await, Ok(Some(key_id.clone())));
    assert_eq!(shared.inner.ids(), vec![key_id.clone()]);

    // The old key cannot be removed: the new one is taken back out, so
    // the store never keeps a key the device does not know of.
    shared.refuse_puts.store(false, SeqCst);
    *shared.refuse_removing.lock().expect("refusing") = Some(key_id.clone());
    assert!(matches!(
        controller.new_recovery_key().await,
        Err(LocalError::Storage(_))
    ));
    assert_eq!(controller.backup_key_id().await, Ok(Some(key_id.clone())));
    assert_eq!(shared.inner.ids(), vec![key_id.clone()]);
    *shared.refuse_removing.lock().expect("refusing") = None;
    controller.new_recovery_key().await.expect("new key");
    let new_id = controller
        .backup_key_id()
        .await
        .expect("id")
        .expect("a key");
    assert_eq!(shared.inner.ids(), vec![new_id]);
    assert_eq!(controller.key_sharing().await, Ok(Some(true)));
    phone.shut_down().await;
}

#[tokio::test]
async fn the_readable_export_holds_every_record_and_disarms_formulas() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let exports = tempfile::tempdir().expect("dir");
    assert_eq!(
        controller.export_readable(exports.path()).await.err(),
        Some(LocalError::NotOpen)
    );
    assert_eq!(
        controller.export_backup(exports.path()).await.err(),
        Some(LocalError::NotOpen)
    );
    let created = controller
        .create_local("Notebook", "Ada Lovelace")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    let (status, body) = call(
        &controller,
        "POST",
        &format!(
            "/api/v1/workspaces/{}/objects/custom:note/records",
            created.id
        ),
        Some(json!({"name": "=HYPERLINK(\"http://example.test\")"})),
    )
    .await;
    assert_eq!(status, 201, "{body}");

    let path = controller
        .export_readable(exports.path())
        .await
        .expect("export");
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("zip"));
    let bytes = std::fs::read(&path).expect("read");
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    assert!(contains(&bytes, b"objects.json"));
    assert!(contains(&bytes, b"custom_note.csv"));
    assert!(contains(&bytes, b"Id,Name,Owner,Created,Updated"));
    assert!(contains(&bytes, b"Call the plumber"));
    assert!(contains(&bytes, b"Ada Lovelace"));
    assert!(contains(
        &bytes,
        b"\"'=HYPERLINK(\"\"http://example.test\"\")\""
    ));
    assert!(contains(&bytes, b"\"api_name\": \"custom:note\""));
    phone.shut_down().await;
}

/// A backup made by hand under `recovery`'s key, holding `manifest`, as a
/// file another person could hand the member.
async fn crafted_backup(directory: &Path, recovery: &str, manifest: Value) -> PathBuf {
    let files = platform_storage::sqlite::SqliteTenantDatabases::new(directory.join("craft"), &[])
        .with_keys(Arc::new(MemoryKeys::new()));
    let tenant = Uuid::now_v7();
    files.create(tenant).await.expect("create");
    let key = platform_device::backup::RecoveryKey::parse(recovery)
        .expect("key")
        .backup_key()
        .expect("derive");
    let path = directory.join(format!("crafted-{tenant}.workspace-backup"));
    files
        .export_copy(tenant, &path, &key.key, &manifest.to_string())
        .await
        .expect("export");
    files.close_all().await;
    path
}

fn manifest_for(key_id: &str, set_id: &str) -> Value {
    json!({
        "format": 1,
        "key_id": key_id,
        "set_id": set_id,
        "made_at": "2026-12-06T09:00:00Z",
        "workspace": {
            "id": Uuid::now_v7(),
            "name": "Planted",
            "owner_id": Uuid::now_v7(),
            "owner_name": "Mallory",
            "role_id": Uuid::now_v7(),
            "created_at": "2026-12-01T09:00:00Z"
        }
    })
}

#[tokio::test]
async fn a_backup_cannot_claim_another_key_or_a_path_for_its_set() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    let mine = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    let victim_id = controller.backup_key_id().await.expect("id").expect("kept");
    controller.close_local().await;

    let attacker = platform_device::backup::RecoveryKey::generate()
        .expect("key")
        .display();
    let attacker_id = platform_device::backup::RecoveryKey::parse(&attacker)
        .expect("key")
        .backup_key()
        .expect("derive")
        .id;
    // Its manifest names the member's key id, not the one that opens it.
    let claiming = crafted_backup(
        exports.path(),
        &attacker,
        manifest_for(&victim_id, "0a0b0c0d"),
    )
    .await;
    assert_eq!(
        controller
            .restore_backup(&claiming, Some(&attacker))
            .await
            .err(),
        Some(LocalError::NotABackup)
    );
    // A set id that is a path.
    let pathed = crafted_backup(
        exports.path(),
        &attacker,
        manifest_for(&attacker_id, "x/../../y"),
    )
    .await;
    assert_eq!(
        controller
            .restore_backup(&pathed, Some(&attacker))
            .await
            .err(),
        Some(LocalError::NotABackup)
    );
    assert_eq!(controller.local_workspaces().await.expect("list").len(), 1);
    // The member's own backup still restores without its recovery key
    // elsewhere, and the key held for its id is still the member's.
    let mut other = Phone::new();
    other.backup_keys = phone.backup_keys.clone();
    let restored = other
        .launch()
        .await
        .restore_backup(&mine.path, None)
        .await
        .expect("restore");
    assert_eq!(restored.id, created.id);
    phone.shut_down().await;
    other.shut_down().await;
}

#[tokio::test]
async fn a_failed_first_backup_keeps_no_key_it_never_showed() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    // A directory that cannot be written: a file stands in its place.
    let blocked = exports.path().join("blocked");
    std::fs::write(&blocked, "not a directory").expect("write");
    assert!(controller.export_backup(&blocked).await.is_err());
    assert_eq!(controller.backup_key_id().await.expect("id"), None);
    // So the next backup shows its recovery key.
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    assert!(backup.recovery_key.is_some());
    assert!(!format!("{backup:?}").contains(backup.recovery_key.as_deref().expect("key")));
    phone.shut_down().await;
}

#[tokio::test]
async fn a_first_backup_uses_the_key_it_made_without_reading_it_back() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    // Once a key is kept, the keychain refuses to read it back.
    phone
        .backup_keys
        .refuse_reads_after_put
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    // The member is shown the recovery key of the key that was kept.
    let recovery_key = backup.recovery_key.clone().expect("recovery key");
    phone
        .backup_keys
        .refuse_reads_after_put
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let id = controller.backup_key_id().await.expect("id").expect("kept");
    assert!(backup.path.to_string_lossy().contains(&id));
    let elsewhere = Phone::new().launch().await;
    elsewhere
        .restore_backup(&backup.path, Some(&recovery_key))
        .await
        .expect("restore with the shown recovery key");
    phone.shut_down().await;
    elsewhere.shut_down().await;
}

#[tokio::test]
async fn a_readable_export_that_fails_leaves_earlier_ones() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    // Earlier exports, under every name the next few seconds could give.
    let now = chrono::Utc::now();
    let earlier: Vec<PathBuf> = (0..5)
        .map(|second| {
            let at = now + chrono::Duration::seconds(second);
            let path = exports
                .path()
                .join(format!("export-{}.zip", at.format("%Y%m%dT%H%M%SZ")));
            std::fs::write(&path, "an earlier export").expect("write");
            path
        })
        .collect();
    let made = controller.export_readable(exports.path()).await;
    for path in &earlier {
        assert_eq!(
            std::fs::read_to_string(path).expect("kept"),
            "an earlier export"
        );
    }
    let made = made.expect("export");
    assert!(!earlier.contains(&made));
    phone.shut_down().await;
}

/// What the open workspace's navigation lists, by id.
async fn navigation(controller: &Controller, workspace: Uuid) -> Vec<String> {
    let (status, ui) = call(
        controller,
        "GET",
        &format!("/api/v1/workspaces/{workspace}/ui/contributions"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{ui}");
    ui["navigation"]
        .as_array()
        .expect("navigation")
        .iter()
        .filter_map(|entry| entry["id"].as_str().map(str::to_owned))
        .collect()
}

/// The apps the open workspace offers, in order, with their items' routes.
async fn offered_apps(controller: &Controller, workspace: Uuid) -> Vec<(String, Vec<String>)> {
    let (status, ui) = call(
        controller,
        "GET",
        &format!("/api/v1/workspaces/{workspace}/ui/contributions"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{ui}");
    ui["apps"]
        .as_array()
        .expect("apps")
        .iter()
        .map(|app| {
            (
                app["id"].as_str().unwrap_or_default().to_owned(),
                app["items"]
                    .as_array()
                    .expect("items")
                    .iter()
                    .filter_map(|item| item["route"].as_str().map(str::to_owned))
                    .collect(),
            )
        })
        .collect()
}

fn every_plugin() -> Vec<String> {
    [
        "platform.sales",
        "platform.fieldservice",
        "platform.contacts",
        "platform.activities",
        "platform.themes",
    ]
    .map(str::to_owned)
    .to_vec()
}

#[tokio::test]
async fn a_local_workspace_starts_with_the_plugins_chosen() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local_with("Tuga", "Ada", &every_plugin())
        .await
        .expect("created");
    let nav = navigation(&controller, created.id).await;
    for object in [
        "objects.platform.sales:lead",
        "objects.platform.sales:opportunity",
        "objects.platform.fieldservice:request",
        "objects.platform.fieldservice:job",
        "objects.platform.fieldservice:visit",
        "objects.platform.contacts:person",
        "objects.platform.contacts:organisation",
        "objects.platform.activities:task",
        "objects.platform.activities:event",
    ] {
        assert!(
            nav.contains(&object.to_owned()),
            "{object} missing from {nav:?}"
        );
    }
    let plugins = controller.local_plugins().await.expect("plugins");
    assert!(plugins.iter().all(|plugin| plugin.enabled), "{plugins:?}");

    // Jobs comes first, so it is what opens (ADR 0041 §6); then Sales' app,
    // without reports, which a local workspace does not serve.
    let (status, ui) = call(
        &controller,
        "GET",
        &format!("/api/v1/workspaces/{}/ui/contributions", created.id),
        None,
    )
    .await;
    assert_eq!(status, 200, "{ui}");
    assert_eq!(ui["apps"][1]["id"], "platform.sales:sales", "{ui}");
    assert_eq!(ui["apps"][1]["label"], "Sales", "{ui}");
    let items: Vec<&str> = ui["apps"][1]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["route"].as_str())
        .collect();
    assert_eq!(
        items,
        [
            "/o/platform.sales:lead",
            "/o/platform.sales:opportunity",
            "/o/platform.sales:opportunity?view=board",
        ],
        "{ui}"
    );
    // Field Service's Jobs app: requests, jobs, visits and the schedule,
    // then Contacts' people and organisations, who the work is for.
    assert_eq!(ui["apps"].as_array().map(Vec::len), Some(2), "{ui}");
    assert_eq!(ui["apps"][0]["id"], "platform.fieldservice:jobs", "{ui}");
    assert_eq!(ui["apps"][0]["label"], "Jobs", "{ui}");
    assert_eq!(ui["apps"][0]["icon"], "jobs", "{ui}");
    let items: Vec<&str> = ui["apps"][0]["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter_map(|item| item["route"].as_str())
        .collect();
    assert_eq!(
        items,
        [
            "/o/platform.fieldservice:request",
            "/o/platform.fieldservice:job",
            "/o/platform.fieldservice:visit",
            "/o/platform.fieldservice:visit?view=calendar",
            "/o/platform.contacts:person",
            "/o/platform.contacts:organisation",
        ],
        "{ui}"
    );

    // Their records go through the bridge's engine routes, as the owner.
    let base = format!("/api/v1/workspaces/{}", created.id);
    let (status, person) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.contacts:person/records"),
        Some(json!({
            "platform.contacts:first_name": "Grace",
            "platform.contacts:last_name": "Hopper",
        })),
    )
    .await;
    assert_eq!(status, 201, "{person}");
    assert_eq!(person["name"], "Grace Hopper");
    let (status, lead) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.sales:lead/records"),
        Some(json!({"name": "Acme renewal"})),
    )
    .await;
    assert_eq!(status, 201, "{lead}");

    // A job and its visit, on the phone with no server (ADR 0041).
    let (status, job) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.fieldservice:job/records"),
        Some(json!({
            "name": "Boiler service",
            "platform.fieldservice:site_address": {"line1": "Rua Augusta 100", "locality": "Lisboa", "country": "PT"},
        })),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    assert_eq!(job["platform.fieldservice:status"], "unscheduled");
    let (status, visit) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.fieldservice:visit/records"),
        Some(json!({
            "name": "First visit",
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:scheduled_start": "2026-12-09T09:00:00Z",
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    let (status, visit) = call(
        &controller,
        "PATCH",
        &format!(
            "{base}/objects/platform.fieldservice:visit/records/{}",
            visit["id"].as_str().expect("visit id")
        ),
        Some(json!({"expected_version": visit["version"], "platform.fieldservice:status": "in_progress"})),
    )
    .await;
    assert_eq!(status, 200, "{visit}");
    assert!(
        visit["platform.fieldservice:started_at"].is_string(),
        "{visit}"
    );

    // The apps' Today cards (ADR 0041 §5), answered by the local engine.
    // A local workspace serves no reports: no report card, and a card
    // linking to a report links nowhere.
    let (_, ui) = call(
        &controller,
        "GET",
        &format!("{base}/ui/contributions"),
        None,
    )
    .await;
    let cards = |app: usize| -> Vec<String> {
        ui["apps"][app]["cards"]
            .as_array()
            .expect("cards")
            .iter()
            .filter_map(|card| card["id"].as_str().map(str::to_owned))
            .collect()
    };
    assert_eq!(
        cards(1),
        [
            "platform.sales:my_open_opportunities",
            "platform.sales:new_leads_this_week"
        ],
        "{ui}"
    );
    assert_eq!(
        cards(0),
        [
            "platform.fieldservice:next_visit",
            "platform.fieldservice:done_today",
            "platform.fieldservice:todays_visits",
            "platform.fieldservice:requests_to_assess",
            "platform.fieldservice:unscheduled_jobs",
        ],
        "{ui}"
    );
    assert!(ui["apps"][0]["cards"][4]["route"].is_null(), "{ui}");
    let card = |id: &str| {
        let path = format!("{base}/dashboard-cards/{id}");
        let controller = &controller;
        async move { call(controller, "GET", &path, None).await }
    };
    let (status, leads) = card("platform.sales:new_leads_this_week").await;
    assert_eq!(status, 200, "{leads}");
    assert_eq!(leads["count"], 1, "{leads}");
    assert_eq!(
        leads["compare"],
        json!({"label": "last week", "count": 0}),
        "{leads}"
    );
    let (status, done) = card("platform.fieldservice:done_today").await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["compare"]["label"], "yesterday", "{done}");
    let (status, next) = card("platform.fieldservice:next_visit").await;
    assert_eq!(status, 200, "{next}");
    assert_eq!(next["presentation"], "next", "{next}");
    let (status, mine) = card("platform.sales:my_open_opportunities").await;
    assert_eq!(status, 200, "{mine}");
    assert_eq!(mine["records"], json!([]), "{mine}");
    let (status, pipeline) = card("platform.sales:open_pipeline").await;
    assert_eq!(status, 404, "{pipeline}");

    // Activities, installed last, relates tasks to the others' objects.
    let (status, task) = call(
        &controller,
        "GET",
        &format!("{base}/objects/platform.activities:task"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{task}");
    let allowed = |field: &str| -> Vec<String> {
        task["fields"]
            .as_array()
            .expect("fields")
            .iter()
            .find(|candidate| candidate["api_name"] == field)
            .and_then(|found| found["reference_objects"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|target| target.as_str().map(str::to_owned))
            .collect()
    };
    let related = allowed("platform.activities:related_to");
    for target in [
        "platform.sales:opportunity",
        "platform.contacts:person",
        "platform.contacts:organisation",
    ] {
        assert!(
            related.contains(&target.to_owned()),
            "{target} not in {related:?}"
        );
    }
    let who = allowed("platform.activities:who");
    for target in ["platform.sales:lead", "platform.contacts:person"] {
        assert!(who.contains(&target.to_owned()), "{target} not in {who:?}");
    }
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn plugins_are_enabled_and_disabled_in_the_open_workspace() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Tuga", "Ada")
        .await
        .expect("created");
    assert!(navigation(&controller, created.id).await.is_empty());
    assert!(controller
        .local_plugins()
        .await
        .expect("plugins")
        .iter()
        .all(|plugin| !plugin.enabled));

    controller
        .set_local_plugins(&[("platform.sales".to_owned(), true)])
        .await
        .expect("enabled");
    assert!(navigation(&controller, created.id)
        .await
        .contains(&"objects.platform.sales:lead".to_owned()));
    let base = format!("/api/v1/workspaces/{}", created.id);
    let (status, lead) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.sales:lead/records"),
        Some(json!({"name": "Acme renewal"})),
    )
    .await;
    assert_eq!(status, 201, "{lead}");
    let lead = lead["id"].as_str().expect("id").to_owned();

    // Disabling keeps the records, out of service.
    controller
        .set_local_plugins(&[("platform.sales".to_owned(), false)])
        .await
        .expect("disabled");
    assert!(!navigation(&controller, created.id)
        .await
        .contains(&"objects.platform.sales:lead".to_owned()));
    let path = format!("{base}/objects/platform.sales:lead/records/{lead}");
    assert_eq!(call(&controller, "GET", &path, None).await.0, 404);

    // Enabling again brings them back, also after a restart.
    controller
        .set_local_plugins(&[("platform.sales".to_owned(), true)])
        .await
        .expect("enabled again");
    controller.close_local().await;
    drop(controller);
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("opened");
    let (status, record) = call(&controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{record}");
    assert_eq!(record["name"], "Acme renewal");
    let sales = controller
        .local_plugins()
        .await
        .expect("plugins")
        .into_iter()
        .find(|plugin| plugin.id == "platform.sales")
        .expect("sales");
    assert!(sales.enabled);
    controller.close_local().await;
    phone.shut_down().await;
}

/// Which app a phone-only workspace opens in follows its plugins (ADR 0041
/// §6): Sales alone as before, Jobs once Field Service is on, also when the
/// workspace is opened again; and Jobs lists people and organisations only
/// while Contacts is on.
#[tokio::test]
async fn jobs_comes_first_and_lists_customers_while_contacts_is_on() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local_with("Tuga", "Ada", &["platform.sales".to_owned()])
        .await
        .expect("created");
    let ids = |apps: &[(String, Vec<String>)]| -> Vec<String> {
        apps.iter().map(|(id, _)| id.clone()).collect()
    };
    let sales = "platform.sales:sales";
    let jobs = "platform.fieldservice:jobs";
    let apps = offered_apps(&controller, created.id).await;
    assert_eq!(ids(&apps), [sales], "as before, without Field Service");

    let own = [
        "/o/platform.fieldservice:request",
        "/o/platform.fieldservice:job",
        "/o/platform.fieldservice:visit",
        "/o/platform.fieldservice:visit?view=calendar",
    ];
    let customers = [
        "/o/platform.contacts:person",
        "/o/platform.contacts:organisation",
    ];
    let set = |plugin: &'static str, enabled: bool| {
        let controller = &controller;
        async move {
            controller
                .set_local_plugins(&[(plugin.to_owned(), enabled)])
                .await
                .expect("set")
        }
    };
    set("platform.fieldservice", true).await;
    let apps = offered_apps(&controller, created.id).await;
    assert_eq!(ids(&apps), [jobs, sales]);
    assert_eq!(apps[0].1, own, "nothing of Contacts, which is off");

    set("platform.contacts", true).await;
    let apps = offered_apps(&controller, created.id).await;
    assert_eq!(apps[0].1, [&own[..], &customers[..]].concat());
    set("platform.contacts", false).await;
    let apps = offered_apps(&controller, created.id).await;
    assert_eq!(ids(&apps), [jobs, sales]);
    assert_eq!(apps[0].1, own, "gone with Contacts, and the app stays");
    set("platform.contacts", true).await;

    // Opened again, as after the app updates.
    controller.close_local().await;
    drop(controller);
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("opened");
    let apps = offered_apps(&controller, created.id).await;
    assert_eq!(ids(&apps), [jobs, sales]);
    assert_eq!(apps[0].1, [&own[..], &customers[..]].concat());
    controller
        .set_local_plugins(&[("platform.fieldservice".to_owned(), false)])
        .await
        .expect("disabled");
    let apps = offered_apps(&controller, created.id).await;
    assert_eq!(ids(&apps), [sales], "Contacts alone does not offer Jobs");
    controller.close_local().await;
    phone.shut_down().await;
}

/// The owner of a local workspace decides whether address lookup is on
/// for the iPhone (ADR 0046 §4.3): undecided until they do, saved as the
/// workspace's setting, and read by the shell from the open workspace.
#[tokio::test]
async fn the_owner_turns_address_lookup_on_and_the_shell_reads_it() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    assert!(controller.workspace_settings().await.is_none(), "none open");
    let created = controller
        .create_local("Lookup", "Ada")
        .await
        .expect("created");
    let contributions = format!("/api/v1/workspaces/{}/ui/contributions", created.id);
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert!(
        ui["permissions"]
            .as_array()
            .is_some_and(|held| held.contains(&json!("maps.settings.manage"))),
        "{ui}"
    );
    let settings = format!(
        "/api/v1/workspaces/{}/objects/workspace-settings",
        created.id
    );
    let (status, read) = call(&controller, "GET", &settings, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["address_lookup"], json!({}), "undecided: {read}");
    let undecided = controller.workspace_settings().await.expect("open");
    assert_eq!(undecided.address_lookup.decision("ios"), None);

    let (status, refused) = call(
        &controller,
        "PUT",
        &settings,
        Some(json!({"address_lookup": {"windows": true}, "expected_version": read["version"]})),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(
        refused["errors"][0]["code"], "settings.address_lookup_invalid",
        "{refused}"
    );
    let (status, on) = call(
        &controller,
        "PUT",
        &settings,
        Some(json!({"address_lookup": {"ios": true}, "expected_version": read["version"]})),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["address_lookup"], json!({"ios": true}));
    let read = controller.workspace_settings().await.expect("open");
    assert!(read.address_lookup.on("ios"));

    // Kept with the workspace, also after a restart.
    controller.close_local().await;
    assert!(controller.workspace_settings().await.is_none(), "closed");
    drop(controller);
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("opened");
    let kept = controller.workspace_settings().await.expect("open");
    assert!(kept.address_lookup.on("ios"));
    controller.close_local().await;
    phone.shut_down().await;
}

/// The owner of a local workspace decides whether members may save a
/// record's person to the iPhone's Contacts (ADR 0052 §2): off until they
/// turn it on, saved as the workspace's setting, and read by the shell from
/// the open workspace.
#[tokio::test]
async fn the_owner_allows_add_to_contacts_and_the_shell_reads_it() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Contacts", "Ada")
        .await
        .expect("created");
    let contributions = format!("/api/v1/workspaces/{}/ui/contributions", created.id);
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert!(
        ui["permissions"]
            .as_array()
            .is_some_and(|held| held.contains(&json!("contacts.export.manage"))),
        "{ui}"
    );
    let settings = format!(
        "/api/v1/workspaces/{}/objects/workspace-settings",
        created.id
    );
    let (status, read) = call(&controller, "GET", &settings, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["contacts_export_ios"], json!(false), "off: {read}");
    let off = controller.workspace_settings().await.expect("open");
    assert!(!off.contacts_export_ios);

    let (status, refused) = call(
        &controller,
        "PUT",
        &settings,
        Some(json!({"contacts_export_ios": "yes", "expected_version": read["version"]})),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(
        refused["errors"][0]["code"], "settings.contacts_export_ios_invalid",
        "{refused}"
    );
    let (status, on) = call(
        &controller,
        "PUT",
        &settings,
        Some(json!({"contacts_export_ios": true, "expected_version": read["version"]})),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["contacts_export_ios"], json!(true));
    assert!(
        controller
            .workspace_settings()
            .await
            .expect("open")
            .contacts_export_ios
    );

    // Kept with the workspace, also after a restart.
    controller.close_local().await;
    drop(controller);
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("opened");
    assert!(
        controller
            .workspace_settings()
            .await
            .expect("open")
            .contacts_export_ios
    );
    controller.close_local().await;
    phone.shut_down().await;
}

/// The themes plugin has no objects, so it is enabled from the workspace's
/// features rather than by putting objects in service (ADR 0047 §10), and
/// its themes are offered while it is.
#[tokio::test]
async fn the_themes_plugin_is_enabled_from_the_features_and_offers_its_themes() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Tuga", "Ada")
        .await
        .expect("created");
    let offered = |ui: &Value| -> Vec<String> {
        ui["themes"]["offered"]
            .as_array()
            .map(|themes| {
                themes
                    .iter()
                    .filter_map(|theme| theme["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let contributions = format!("/api/v1/workspaces/{}/ui/contributions", created.id);
    let enabled = |plugins: Vec<platform_device::plugins::LocalPlugin>| {
        plugins
            .into_iter()
            .find(|plugin| plugin.id == "platform.themes")
            .map(|plugin| plugin.enabled)
    };
    assert_eq!(
        enabled(controller.local_plugins().await.expect("plugins")),
        Some(false)
    );
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert!(offered(&ui).is_empty(), "{ui}");

    controller
        .set_local_plugins(&[("platform.themes".to_owned(), true)])
        .await
        .expect("enabled");
    assert_eq!(
        enabled(controller.local_plugins().await.expect("plugins")),
        Some(true)
    );
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert_eq!(
        offered(&ui),
        [
            "platform.themes:tuga",
            "platform.themes:mae",
            "platform.themes:avo",
            "platform.themes:hi_vis",
            "platform.themes:azulejo",
            "platform.themes:night_shift"
        ],
        "{ui}"
    );

    // Kept with the workspace, also after a restart.
    controller.close_local().await;
    drop(controller);
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("opened");
    assert_eq!(
        enabled(controller.local_plugins().await.expect("plugins")),
        Some(true)
    );
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert_eq!(offered(&ui).len(), 6, "{ui}");

    // The owner chooses the workspace's default (ADR 0047 §8): they hold
    // the permission, and the contributions name the theme as the default.
    assert_eq!(ui["themes"]["default"], "original", "{ui}");
    assert!(
        ui["permissions"]
            .as_array()
            .is_some_and(|held| held.contains(&json!("workspace.settings.manage"))),
        "{ui}"
    );
    let settings = format!(
        "/api/v1/workspaces/{}/objects/workspace-settings",
        created.id
    );
    // A local workspace keeps its one member's appearance on the device:
    // it serves no workspace copy (ADR 0047 §8).
    let mine = format!("/api/v1/workspaces/{}/me/appearance", created.id);
    let (status, refused) = call(&controller, "GET", &mine, None).await;
    assert_eq!(refused["code"], "local.unavailable", "{status} {refused}");
    let (status, read) = call(&controller, "GET", &settings, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["default_theme"], Value::Null);
    let (status, refused) = call(
        &controller,
        "PUT",
        &settings,
        Some(json!({"default_theme": "tuga;color:red", "expected_version": read["version"]})),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(
        refused["errors"][0]["code"], "settings.default_theme_invalid",
        "{refused}"
    );
    let before = ui["revision"].clone();
    let (status, chosen) = call(
        &controller,
        "PUT",
        &settings,
        Some(json!({"default_theme": "platform.themes:tuga", "expected_version": read["version"]})),
    )
    .await;
    assert_eq!(status, 200, "{chosen}");
    assert_eq!(chosen["default_theme"], "platform.themes:tuga");
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert_eq!(ui["themes"]["default"], "platform.themes:tuga", "{ui}");
    // A new default changes no page: the revision the shell rebuilds its
    // pages on stays the same (review on #417).
    assert_eq!(ui["revision"], before, "{ui}");

    // With the plugin off its theme is not offered, so the default falls
    // back to the built-in theme; the choice is kept, and comes back.
    controller
        .set_local_plugins(&[("platform.themes".to_owned(), false)])
        .await
        .expect("disabled");
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert!(offered(&ui).is_empty(), "{ui}");
    assert_eq!(ui["themes"]["default"], "original", "{ui}");
    let (_, kept) = call(&controller, "GET", &settings, None).await;
    assert_eq!(kept["default_theme"], "platform.themes:tuga");
    controller
        .set_local_plugins(&[("platform.themes".to_owned(), true)])
        .await
        .expect("enabled again");
    let (_, ui) = call(&controller, "GET", &contributions, None).await;
    assert_eq!(ui["themes"]["default"], "platform.themes:tuga", "{ui}");
    controller.close_local().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn only_carried_plugins_and_only_an_open_workspace() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    assert!(matches!(
        controller
            .create_local_with("Tuga", "Ada", &["example.elsewhere".to_owned()])
            .await,
        Err(LocalError::UnknownPlugin)
    ));
    // Nothing was made.
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    assert!(phone.local_keys.is_empty());
    assert!(matches!(
        controller.local_plugins().await,
        Err(LocalError::NotOpen)
    ));
    assert!(matches!(
        controller
            .set_local_plugins(&[("platform.sales".to_owned(), true)])
            .await,
        Err(LocalError::NotOpen)
    ));
    controller
        .create_local("Tuga", "Ada")
        .await
        .expect("created");
    assert!(matches!(
        controller
            .set_local_plugins(&[("example.elsewhere".to_owned(), true)])
            .await,
        Err(LocalError::UnknownPlugin)
    ));
    controller.close_local().await;
    phone.shut_down().await;
}

/// The automatic backups in `folder`, by name, oldest first.
fn backups_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("folder")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("auto-") && name.ends_with(".workspace-backup"))
        .collect();
    names.sort();
    names
}

fn folder_of(path: &Path) -> platform_device::auto_backup::BackupFolder {
    platform_device::auto_backup::BackupFolder::new(
        path.to_string_lossy().as_bytes().to_vec(),
        "Backups",
    )
}

/// A record saved through the bridge, as the shell reports each write.
async fn change(controller: &Controller, workspace: Uuid) {
    let (status, body) = call(
        controller,
        "POST",
        &format!("/api/v1/workspaces/{workspace}/objects/custom:note/records"),
        Some(json!({"name": "Water the plants"})),
    )
    .await;
    assert_eq!(status, 201, "{body}");
    controller.local_change();
    // Backups are named to the millisecond.
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
}

#[tokio::test]
async fn automatic_backups_go_to_the_chosen_folder_and_the_newest_five_stay() {
    use platform_device::auto_backup::BackupTrigger;
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    let folder = tempfile::tempdir().expect("folder");
    std::fs::write(folder.path().join("notes.txt"), "mine").expect("write");

    // Never before the recovery key has been shown.
    assert_eq!(
        controller
            .choose_backup_folder(folder_of(folder.path()))
            .await
            .err(),
        Some(LocalError::RecoveryKeyFirst)
    );
    assert!(backups_in(folder.path()).is_empty());
    let recovery = controller.new_recovery_key().await.expect("key");
    // The member saves a manual export of this workspace in the same
    // folder: it is older than every automatic backup, and stays.
    let exports = tempfile::tempdir().expect("exports");
    let manual = controller
        .export_backup(exports.path())
        .await
        .expect("export")
        .path;
    let manual_name = manual.file_name().expect("name").to_owned();
    std::fs::copy(&manual, folder.path().join(&manual_name)).expect("save");
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;

    // Chosen: backed up at once.
    let status = controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    assert!(status.on);
    assert_eq!(status.folder_name.as_deref(), Some("Backups"));
    assert!(status.last_backup_at.is_some());
    assert_eq!(status.failure, None);
    assert_eq!(backups_in(folder.path()).len(), 1);

    // Going to the background without a change makes none.
    controller
        .auto_backup(BackupTrigger::Background)
        .await
        .expect("background");
    assert_eq!(backups_in(folder.path()).len(), 1);
    // A change made within the day waits for the background or a close.
    change(&controller, created.id).await;
    controller
        .auto_backup(BackupTrigger::Changed)
        .await
        .expect("changed");
    assert_eq!(backups_in(folder.path()).len(), 1);

    for _ in 0..6 {
        controller
            .auto_backup(BackupTrigger::Background)
            .await
            .expect("background");
        change(&controller, created.id).await;
    }
    let kept = backups_in(folder.path());
    assert_eq!(kept.len(), 5, "{kept:?}");
    // Only the automatic backups: the member's files stay, their manual
    // export too, and no partial copy is left.
    assert!(folder.path().join("notes.txt").exists());
    assert!(folder.path().join(&manual_name).exists());
    assert!(!std::fs::read_dir(folder.path())
        .expect("folder")
        .filter_map(Result::ok)
        .any(|entry| entry.file_name().to_string_lossy().ends_with(".partial")));

    // Closing after a change backs up once more; the oldest goes.
    let before = backups_in(folder.path());
    controller.close_local().await;
    controller.backups_written().await;
    let after = backups_in(folder.path());
    assert_eq!(after.len(), 5);
    assert_ne!(before, after);
    assert!(!after.contains(&before[0]));

    // The newest restores elsewhere with the recovery key, and the folder
    // is this device's alone: it never travels in a backup.
    let elsewhere = Phone::new().launch().await;
    let restored = elsewhere
        .restore_backup(
            &folder.path().join(after.last().expect("newest")),
            Some(&recovery),
        )
        .await
        .expect("restore");
    assert_eq!(restored.id, created.id);
    assert_eq!(restored.auto_backup, None);
    for local in elsewhere.local_workspaces().await.expect("list") {
        assert_eq!(local.auto_backup, None);
    }
    elsewhere.shut_down().await;
    phone.shut_down().await;
}

#[tokio::test]
async fn closing_backs_up_only_a_workspace_that_changed() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;

    // Opened and closed without a change: nothing new.
    controller.close_local().await;
    controller.backups_written().await;
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("open");
    controller.close_local().await;
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 1);

    // The folder is remembered across a restart, and a change is backed
    // up on close.
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("open");
    assert!(controller.backup_status().await.expect("status").on);
    change(&controller, created.id).await;
    controller.close_local().await;
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 2);

    // Turned off: changes are no longer backed up, and the backups stay.
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("open");
    let status = controller.stop_backups().await.expect("stopped");
    assert!(!status.on);
    assert!(status.last_backup_at.is_some());
    change(&controller, created.id).await;
    controller.close_local().await;
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 2);
    phone.shut_down().await;
}

#[tokio::test]
async fn a_folder_that_is_gone_turns_automatic_backups_off_and_says_so() {
    use platform_device::auto_backup::BackupTrigger;
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().to_path_buf();
    controller
        .choose_backup_folder(folder_of(&path))
        .await
        .expect("chosen");
    drop(folder);

    change(&controller, created.id).await;
    let status = controller
        .auto_backup(BackupTrigger::Background)
        .await
        .expect("background")
        .expect("open");
    assert!(!status.on);
    assert!(status.last_backup_at.is_some());
    let failure = status.failure.expect("failure");
    assert_eq!(failure.code, "backup.folder_gone");
    assert!(failure.stopped);

    // Kept after a restart, until a folder is chosen again.
    controller.close_local().await;
    controller.backups_written().await;
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("open");
    let status = controller.backup_status().await.expect("status");
    assert!(!status.on);
    assert_eq!(
        status.failure.map(|failure| failure.code),
        Some("backup.folder_gone")
    );
    let again = tempfile::tempdir().expect("folder");
    let status = controller
        .choose_backup_folder(folder_of(again.path()))
        .await
        .expect("chosen");
    assert!(status.on);
    assert_eq!(status.failure, None);
    assert_eq!(backups_in(again.path()).len(), 1);
    phone.shut_down().await;
}

#[tokio::test]
async fn a_change_left_at_shut_down_is_backed_up_after_the_next_launch() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    change(&controller, created.id).await;
    // The app quits with the workspace open: nothing is written now.
    phone.shut_down().await;
    assert_eq!(backups_in(folder.path()).len(), 1);

    // Opened, only read and closed: the change from before is backed up.
    let controller = phone.launch().await;
    controller.open_local(created.id).await.expect("open");
    controller.close_local().await;
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 2);
    phone.shut_down().await;
}

#[tokio::test]
async fn a_plugin_turned_on_or_off_is_a_change_to_back_up() {
    use platform_device::auto_backup::BackupTrigger;
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    controller
        .set_local_plugins(&[("platform.sales".to_owned(), true)])
        .await
        .expect("enabled");
    controller
        .auto_backup(BackupTrigger::Background)
        .await
        .expect("background");
    assert_eq!(backups_in(folder.path()).len(), 2);
    let _ = created;
    phone.shut_down().await;
}

#[tokio::test]
async fn closing_does_not_wait_for_a_slow_folder() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    change(&controller, created.id).await;

    // The provider stalls: the workspace still closes at once.
    phone
        .folders
        .held
        .store(true, std::sync::atomic::Ordering::SeqCst);
    tokio::time::timeout(std::time::Duration::from_secs(5), controller.close_local())
        .await
        .expect("the close waited for the folder");
    assert_eq!(controller.status().await.local_id, None);
    assert_eq!(backups_in(folder.path()).len(), 1);

    // Once the provider answers, the backup arrives.
    phone
        .folders
        .held
        .store(false, std::sync::atomic::Ordering::SeqCst);
    phone.folders.release.notify_one();
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 2);
    phone.shut_down().await;
}

/// My day on a phone with no server (ADR 0041 §8, #360): a standalone
/// workspace runs Visit's quick actions, its automations and its rules
/// through the bridge exactly as the server does, and the Next visit card
/// offers them and the checklist.
#[tokio::test]
async fn my_day_runs_in_a_standalone_workspace() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local_with("Tuga", "Ada", &every_plugin())
        .await
        .expect("created");
    let base = format!("/api/v1/workspaces/{}", created.id);
    let visits = format!("{base}/objects/platform.fieldservice:visit/records");
    let items = format!("{base}/objects/platform.fieldservice:checklist_item/records");
    let card = format!("{base}/dashboard-cards/platform.fieldservice:next_visit");
    let (status, job) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.fieldservice:job/records"),
        Some(json!({"name": "Leak under the sink", "platform.fieldservice:client_name": "Rita Lopes"})),
    )
    .await;
    assert_eq!(status, 201, "{job}");
    let start = chrono::Utc::now();
    let (status, visit) = call(
        &controller,
        "POST",
        &visits,
        Some(json!({
            "name": "Leak under the sink",
            "platform.fieldservice:job": job["id"],
            "platform.fieldservice:scheduled_start": start.to_rfc3339(),
            "platform.fieldservice:address": {"line1": "Rua Augusta 100", "locality": "Lisboa", "country": "PT"},
        })),
    )
    .await;
    assert_eq!(status, 201, "{visit}");
    let id = visit["id"].as_str().expect("visit id").to_owned();
    let (status, item) = call(
        &controller,
        "POST",
        &items,
        Some(json!({
            "name": "Close the stopcock",
            "platform.fieldservice:visit": id,
            "platform.fieldservice:required": true,
        })),
    )
    .await;
    assert_eq!(status, 201, "{item}");

    let names = |answer: &Value| -> Vec<String> {
        answer["actions"]
            .as_array()
            .map(|actions| {
                actions
                    .iter()
                    .filter_map(|action| action["name"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let run = |action: &'static str, version: Value, values: Value| {
        let path = format!("{visits}/{id}/quick-actions/{action}");
        let controller = controller.clone();
        async move {
            call(
                &controller,
                "POST",
                &path,
                Some(json!({"expected_version": version, "values": values})),
            )
            .await
        }
    };

    // Scheduled: the card offers On my way and Start, and no checklist yet.
    let (status, answer) = call(&controller, "GET", &card, None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["record"]["id"], id.as_str(), "{answer}");
    assert_eq!(names(&answer), ["on_my_way", "start"], "{answer}");
    assert!(answer["checklist"].is_null(), "{answer}");
    let (status, refused) = run("done", answer["record"]["version"].clone(), json!({})).await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "quick_actions.not_offered", "{refused}");

    let (status, visit) = run("on_my_way", answer["record"]["version"].clone(), json!({})).await;
    assert_eq!(status, 200, "{visit}");
    assert_eq!(visit["platform.fieldservice:status"], "on_the_way");
    let (_, answer) = call(&controller, "GET", &card, None).await;
    assert_eq!(names(&answer), ["start"], "{answer}");

    // Start notes Started at, and the card shows the checklist and Done.
    let (status, visit) = run("start", visit["version"].clone(), json!({})).await;
    assert_eq!(status, 200, "{visit}");
    assert_eq!(visit["platform.fieldservice:status"], "in_progress");
    assert!(
        visit["platform.fieldservice:started_at"].is_string(),
        "{visit}"
    );
    let (_, answer) = call(&controller, "GET", &card, None).await;
    assert_eq!(names(&answer), ["done"], "{answer}");
    // Done always asks for a second press, whatever it asks for.
    assert_eq!(answer["actions"][0]["confirm"], true, "{answer}");
    // The card shows the job's client through the visit's job.
    let through = answer["record"]["through"].as_array().expect("through");
    assert!(
        through
            .iter()
            .any(|field| field["key"] == "platform.fieldservice:client_name"
                && field["value"] == "Rita Lopes"),
        "{answer}"
    );
    let listed = &answer["checklist"]["items"][0];
    assert_eq!(listed["id"], item["id"], "{answer}");
    assert_eq!(listed["required"], true, "{answer}");
    assert_eq!(listed["done"], false, "{answer}");
    assert_eq!(listed["editable"], true, "{answer}");

    // Done is refused while the required item is not done.
    let (status, refused) = run(
        "done",
        visit["version"].clone(),
        json!({"platform.fieldservice:completion_notes": "Replaced the trap"}),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert!(
        refused
            .to_string()
            .contains("Tick every required checklist item"),
        "{refused}"
    );

    // Ticked as the owner, Done goes through and notes Finished at.
    let (status, ticked) = call(
        &controller,
        "PATCH",
        &format!("{items}/{}", item["id"].as_str().expect("item id")),
        Some(json!({"expected_version": listed["version"], "platform.fieldservice:done": true})),
    )
    .await;
    assert_eq!(status, 200, "{ticked}");
    let (status, done) = run(
        "done",
        visit["version"].clone(),
        json!({"platform.fieldservice:completion_notes": "Replaced the trap"}),
    )
    .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["platform.fieldservice:status"], "done");
    assert!(
        done["platform.fieldservice:finished_at"].is_string(),
        "{done}"
    );
    assert_eq!(
        done["platform.fieldservice:completion_notes"],
        "Replaced the trap"
    );

    // Each step is in the visit's history, made by its quick action.
    let (status, history) = call(&controller, "GET", &format!("{visits}/{id}/history"), None).await;
    assert_eq!(status, 200, "{history}");
    let entries = history["data"].as_array().expect("history");
    for (action, status) in [
        ("on_my_way", "on_the_way"),
        ("start", "in_progress"),
        ("done", "done"),
    ] {
        assert!(
            entries.iter().any(|entry| {
                entry["field"] == "platform.fieldservice:status"
                    && entry["new_value"] == status
                    && entry["source"] == json!({"kind": "quick_action", "detail": action})
                    && entry["changed_by"]["name"] == "Ada"
            }),
            "{action} in {history}"
        );
    }
    // The automations' times are recorded as part of the same actions.
    for (field, action) in [("started_at", "start"), ("finished_at", "done")] {
        assert!(
            entries.iter().any(|entry| {
                entry["field"] == format!("platform.fieldservice:{field}").as_str()
                    && entry["source"]["detail"] == action
            }),
            "{field} in {history}"
        );
    }
    // A done visit is not the next one.
    let (_, answer) = call(&controller, "GET", &card, None).await;
    assert!(answer["record"].is_null(), "{answer}");
    // Nor is it reopened: an ordinary save setting its status back is
    // refused by the plugin's rule, as on the server.
    let (status, refused) = call(
        &controller,
        "PATCH",
        &format!("{visits}/{id}"),
        Some(json!({"expected_version": done["version"], "platform.fieldservice:status": "scheduled"})),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert!(
        refused.to_string().contains("records.validation_rule"),
        "{refused}"
    );
    phone.shut_down().await;
}

/// On my way on a phone with no server (ADR 0041 §9, #360): a standalone
/// workspace prepares the text to the client through the bridge exactly as
/// the server does: the number and the merged text only, in the member's
/// language, from the workspace's own template once it has one; and with no
/// number the status is still set and the answer says so.
#[tokio::test]
async fn on_my_way_prepares_a_message_in_a_standalone_workspace() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local_with("Tuga", "Ada Lovelace", &every_plugin())
        .await
        .expect("created");
    let base = format!("/api/v1/workspaces/{}", created.id);
    let jobs = format!("{base}/objects/platform.fieldservice:job/records");
    let visits = format!("{base}/objects/platform.fieldservice:visit/records");
    let templates = format!("{base}/objects/platform.fieldservice:visit/action-messages");
    let visit_for = |job: Value| {
        let (controller, jobs, visits) = (controller.clone(), jobs.clone(), visits.clone());
        async move {
            let (status, job) = call(&controller, "POST", &jobs, Some(job)).await;
            assert_eq!(status, 201, "{job}");
            let (status, visit) = call(
                &controller,
                "POST",
                &visits,
                Some(json!({
                    "name": "Leak under the sink",
                    "platform.fieldservice:job": job["id"],
                    "platform.fieldservice:scheduled_start": chrono::Utc::now().to_rfc3339(),
                })),
            )
            .await;
            assert_eq!(status, 201, "{visit}");
            visit
        }
    };
    let on_my_way = |visit: Value| {
        let (controller, visits) = (controller.clone(), visits.clone());
        async move {
            let id = visit["id"].as_str().expect("visit id").to_owned();
            let (status, moved) = call(
                &controller,
                "POST",
                &format!("{visits}/{id}/quick-actions/on_my_way"),
                Some(json!({"expected_version": visit["version"], "values": {}})),
            )
            .await;
            assert_eq!(status, 200, "{moved}");
            assert_eq!(moved["platform.fieldservice:status"], "on_the_way");
            format!("{visits}/{id}/quick-actions/on_my_way/message")
        }
    };

    // The card says On my way prepares a message; it carries none itself,
    // only the number its Call dials.
    let visit = visit_for(json!({
        "name": "Leak under the sink",
        "platform.fieldservice:client_name": "Maria Silva",
        "platform.fieldservice:client_phone": "+351 912 345 678",
    }))
    .await;
    let (status, card) = call(
        &controller,
        "GET",
        &format!("{base}/dashboard-cards/platform.fieldservice:next_visit"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["actions"][0]["name"], "on_my_way", "{card}");
    assert_eq!(card["actions"][0]["message"], true, "{card}");
    assert!(card["actions"][1].get("message").is_none(), "{card}");
    let maria = json!({"number": "+351912345678", "name": "Maria Silva"});
    assert_eq!(card["record"]["call"], maria, "{card}");
    assert_eq!(card.to_string().matches("912345678").count(), 1, "{card}");

    // The status is set, then the message is written: the number as a
    // leading + and digits, and the text in the member's language.
    let message = on_my_way(visit).await;
    let (status, prepared) =
        call(&controller, "GET", &format!("{message}?locale=pt-PT"), None).await;
    assert_eq!(status, 200, "{prepared}");
    assert_eq!(
        prepared,
        json!({
            "status": "ready",
            "to": "+351912345678",
            "body": "Olá Maria Silva, daqui fala Ada, da Tuga. Estou a caminho.",
        })
    );
    let (_, english) = call(&controller, "GET", &format!("{message}?locale=en"), None).await;
    assert_eq!(
        english["body"],
        "Hi Maria Silva, this is Ada from Tuga. I am on my way."
    );
    // A language that is no language tag chooses nothing.
    let (status, odd) = call(
        &controller,
        "GET",
        &format!("{message}?locale=%7B%7Bx%7D%7D"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{odd}");
    assert_eq!(odd["body"], english["body"]);

    // No number: the status is still set, and the answer says no message.
    let bare =
        visit_for(json!({"name": "No phone", "platform.fieldservice:client_name": "Rui"})).await;
    let message = on_my_way(bare).await;
    let (status, none) = call(&controller, "GET", &message, None).await;
    assert_eq!(status, 200, "{none}");
    assert_eq!(none, json!({"status": "no_number"}));

    // A customer picked from Contacts, and nothing typed on the job: their
    // number and name, and the job's address for a visit made without one.
    let (status, person) = call(
        &controller,
        "POST",
        &format!("{base}/objects/platform.contacts:person/records"),
        Some(json!({
            "platform.contacts:first_name": "João",
            "platform.contacts:last_name": "Pereira",
            "platform.contacts:telephone": "+351 914 222 333",
        })),
    )
    .await;
    assert_eq!(status, 201, "{person}");
    let picked = visit_for(json!({
        "name": "For João",
        "platform.fieldservice:customer": person["id"],
        "platform.fieldservice:site_address":
            {"line1": "Rua Garrett 45", "locality": "Lisboa", "country": "PT"},
    }))
    .await;
    let (status, day) = call(
        &controller,
        "GET",
        &format!("{base}/dashboard-cards/platform.fieldservice:todays_visits"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{day}");
    let shown = day["records"]
        .as_array()
        .expect("records")
        .iter()
        .find(|record| record["id"] == picked["id"])
        .expect("the visit");
    assert_eq!(shown["address"]["line1"], "Rua Garrett 45", "{shown}");
    assert_eq!(shown["through"][0]["value"], "João Pereira", "{shown}");
    // The visit's page and its job's call the same person as the card.
    for record in [
        format!("{visits}/{}", picked["id"].as_str().expect("id")),
        format!(
            "{base}/objects/platform.fieldservice:job/records/{}",
            picked["platform.fieldservice:job"].as_str().expect("job")
        ),
    ] {
        let (status, answer) = call(&controller, "GET", &format!("{record}/call"), None).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(
            answer,
            json!({
                "declared": true,
                "call": {"number": "+351914222333", "name": "João Pereira"},
            })
        );
    }
    // Contacts declares nobody: the page finds the person's own number.
    let person_page = format!(
        "{base}/objects/platform.contacts:person/records/{}/call",
        person["id"].as_str().expect("id")
    );
    let (status, answer) = call(&controller, "GET", &person_page, None).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer, json!({"declared": false, "call": null}));
    let (status, _) = call(
        &controller,
        "GET",
        &format!("{visits}/vis_nothing/call"),
        None,
    )
    .await;
    assert!(status == 404 || status == 400, "{status}");
    let message = on_my_way(picked).await;
    let (status, prepared) =
        call(&controller, "GET", &format!("{message}?locale=pt-PT"), None).await;
    assert_eq!(status, 200, "{prepared}");
    assert_eq!(
        prepared,
        json!({
            "status": "ready",
            "to": "+351914222333",
            "body": "Olá João, daqui fala Ada, da Tuga. Estou a caminho.",
        })
    );

    // The owner's own template: listed with its merge fields, checked when
    // saved, used from then on, and reset to the plugin's.
    let (status, listed) = call(&controller, "GET", &templates, None).await;
    assert_eq!(status, 200, "{listed}");
    let template = &listed["data"][0];
    assert_eq!(template["action"]["name"], "on_my_way", "{listed}");
    assert_eq!(template["action"]["message"]["body"], Value::Null);
    // The workspace's one member manages it, so they may change the text.
    assert_eq!(template["can_edit"], true, "{listed}");
    assert_eq!(template["stale"], json!([]), "{listed}");
    assert_eq!(template["max_length"], 300);
    assert!(
        template["merge_fields"]
            .as_array()
            .expect("merge fields")
            .iter()
            .any(|field| field["token"] == "{{record.job.client_name}}"),
        "{listed}"
    );
    let put = format!("{templates}/on_my_way");
    let version = template["action"]["version"].clone();
    // The preview is written by the same engine, with the owner's own name
    // and workspace and each record detail as its label; a text a save
    // would refuse is refused the same way.
    let (status, previewed) = call(
        &controller,
        "POST",
        &format!("{put}/preview"),
        Some(json!({"body": "Hi[[ {{record.job.client_name|first_word}}]], {{member.first_name}} from {{workspace.name}}."})),
    )
    .await;
    assert_eq!(status, 200, "{previewed}");
    assert_eq!(previewed["status"], "ready", "{previewed}");
    let text = previewed["text"].as_str().expect("a preview");
    assert!(
        text.starts_with("Hi ‹") && text.ends_with("›, Ada from Tuga."),
        "{text}"
    );
    let (status, refused) = call(
        &controller,
        "POST",
        &format!("{put}/preview"),
        Some(json!({"body": "Line one\nLine two"})),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(
        refused["errors"][0]["code"], "quick_actions.message_template_invalid",
        "{refused}"
    );
    for (text, code) in [
        (
            "Hi {{member.password}}",
            "quick_actions.message_field_unknown",
        ),
        (
            "Hi {{member.first_name",
            "quick_actions.message_template_invalid",
        ),
    ] {
        let (status, refused) = call(
            &controller,
            "PUT",
            &put,
            Some(json!({"expected_version": version, "body": text})),
        )
        .await;
        assert_eq!(status, 400, "{refused}");
        assert_eq!(refused["errors"][0]["code"], code, "{refused}");
    }
    let (status, saved) = call(
        &controller,
        "PUT",
        &put,
        Some(json!({
            "expected_version": version,
            "body": "{{member.first_name}} da {{workspace.name}} está a chegar, {{record.job.client_name|first_word}}.",
        })),
    )
    .await;
    assert_eq!(status, 200, "{saved}");
    let visit = visit_for(json!({
        "name": "Boiler",
        "platform.fieldservice:client_name": "Maria Silva",
        "platform.fieldservice:client_phone": "+351 912 345 678",
    }))
    .await;
    let message = on_my_way(visit).await;
    let (_, ours) = call(&controller, "GET", &format!("{message}?locale=en"), None).await;
    assert_eq!(ours["body"], "Ada da Tuga está a chegar, Maria Silva.");
    let (status, reset) = call(
        &controller,
        "PUT",
        &put,
        Some(json!({"expected_version": saved["action"]["version"], "body": null})),
    )
    .await;
    assert_eq!(status, 200, "{reset}");
    assert_eq!(reset["action"]["message"]["body"], Value::Null);
    let (_, again) = call(&controller, "GET", &format!("{message}?locale=en"), None).await;
    assert_eq!(
        again["body"],
        "Hi Maria Silva, this is Ada from Tuga. I am on my way."
    );
    phone.shut_down().await;
}

/// The phone's keys, for a test that reads a workspace's file itself.
struct PhoneKeys(Arc<MemoryLocalKeys>);

#[async_trait]
impl DatabaseKeys for PhoneKeys {
    async fn key(&self, workspace: Uuid) -> Result<DatabaseKey, KeyError> {
        use platform_device::app::LocalKeyStore;
        self.0
            .existing(workspace)
            .await?
            .ok_or(KeyError::Unavailable)
    }

    async fn destroy(&self, _: Uuid) -> Result<(), KeyError> {
        Err(KeyError::Unavailable)
    }
}

/// Where the phone keeps a local workspace's sealed files.
fn sealed_folder(phone: &Phone, workspace: Uuid) -> PathBuf {
    let database = phone
        .local_files(workspace)
        .into_iter()
        .find(|path| path.extension().is_some_and(|kind| kind == "sqlite"))
        .expect("the workspace's file");
    database.with_file_name(format!("{workspace}.files"))
}

/// Waits for what a task of the controller's does.
async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{what} did not happen");
}

/// Adds an erased file's marker to a closed workspace.
async fn add_marker(phone: &Phone, workspace: Uuid) {
    let directory = sealed_folder(phone, workspace);
    let databases = platform_device::device_databases(
        directory.parent().expect("a directory"),
        Arc::new(PhoneKeys(phone.local_keys.clone())),
    );
    let pool = databases.pool(workspace).await.expect("pool");
    sqlx::query(
        "INSERT INTO record_files (tenant_id, id, record_id, field_id, bytes, added_at) \
         VALUES (?1, 'erased', 'gone', 'field', 1, '')",
    )
    .bind(workspace.to_string())
    .execute(&pool)
    .await
    .expect("marker");
    databases.close_all().await;
}

async fn markers(phone: &Phone, workspace: Uuid) -> i64 {
    let directory = sealed_folder(phone, workspace);
    let databases = platform_device::device_databases(
        directory.parent().expect("a directory"),
        Arc::new(PhoneKeys(phone.local_keys.clone())),
    );
    let pool = databases.pool(workspace).await.expect("pool");
    let count = sqlx::query_scalar("SELECT count(*) FROM record_files")
        .fetch_one(&pool)
        .await
        .expect("count");
    databases.close_all().await;
    count
}

/// ADR 0055 §4: a file no row holds is deleted as the workspace opens, and
/// without a backup the markers of erased files go too. That a backup keeps
/// them is `file_sweep`'s own test.
#[tokio::test]
async fn opening_sweeps_files_and_the_markers_no_backup_needs() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    add_marker(&phone, created.id).await;
    let folder = sealed_folder(&phone, created.id);
    std::fs::create_dir(&folder).expect("folder");
    let left = folder.join(Uuid::now_v7().to_string());
    std::fs::write(&left, "sealed").expect("left behind");
    let other = folder.join("notes.txt");
    std::fs::write(&other, "not a sealed file").expect("other");

    controller.open_local(created.id).await.expect("open");
    until("the sweep", || !left.exists()).await;
    assert!(other.exists());
    // Forgetting markers is the sweep's last step.
    for _ in 0..500 {
        if markers(&phone, created.id).await == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    controller.close_local().await;
    assert_eq!(markers(&phone, created.id).await, 0);
    phone.shut_down().await;
}

/// ADR 0055 §5: deleting a workspace takes its files with it.
#[tokio::test]
async fn deleting_a_local_workspace_deletes_its_sealed_files() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let folder = sealed_folder(&phone, created.id);
    std::fs::create_dir(&folder).expect("folder");
    std::fs::write(folder.join(Uuid::now_v7().to_string()), "sealed").expect("file");
    controller.delete_local(created.id).await.expect("deleted");
    assert!(!folder.exists());
    phone.shut_down().await;
}

/// ADR 0055 §4: a wipe cut short leaves a folder without a workspace. The
/// next launch deletes it, but only knowing which workspaces there are.
#[tokio::test]
async fn a_launch_deletes_folders_left_without_a_workspace_only_with_the_list() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    let held = sealed_folder(&phone, created.id);
    let left = held.with_file_name(format!("{}.files", Uuid::now_v7()));
    for folder in [&held, &left] {
        std::fs::create_dir(folder).expect("folder");
        std::fs::write(folder.join(Uuid::now_v7().to_string()), "sealed").expect("file");
    }
    // The list names a workspace whose database is gone too.
    let database = held.with_file_name(format!("{}.sqlite", created.id));
    let aside = database.with_extension("aside");
    phone.shut_down().await;
    std::fs::rename(&database, &aside).expect("aside");

    let refuse = &phone.local_workspaces.refuse_loads;
    refuse.store(true, std::sync::atomic::Ordering::SeqCst);
    phone.launch().await;
    assert!(held.exists() && left.exists(), "nothing goes without it");

    phone.shut_down().await;
    refuse.store(false, std::sync::atomic::Ordering::SeqCst);
    phone.launch().await;
    assert!(held.exists(), "a listed workspace keeps its files");
    assert!(!left.exists(), "the folder left behind goes");
    phone.shut_down().await;
}

/// ADR 0055 §3: the phone locks while a backup is on its way to a slow
/// folder. The lock closes the files without waiting for the provider.
#[tokio::test]
async fn a_lock_does_not_wait_for_a_backup_on_its_way_to_a_folder() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    define_and_save(&controller, created.id).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    let before = backups_in(folder.path()).len();
    change(&controller, created.id).await;
    let held = &phone.folders.held;
    held.store(true, std::sync::atomic::Ordering::SeqCst);
    let copying = {
        let controller = controller.clone();
        tokio::spawn(async move {
            controller
                .auto_backup(platform_device::auto_backup::BackupTrigger::Background)
                .await
        })
    };
    // The copy is made and waits for the provider.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!copying.is_finished(), "the folder is not holding it");
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        controller.suspend_local(),
    )
    .await
    .expect("the lock waited for the folder");
    held.store(false, std::sync::atomic::Ordering::SeqCst);
    phone.folders.release.notify_waiters();
    let _ = copying.await.expect("copying");
    controller.resume_local().await;
    assert_eq!(backups_in(folder.path()).len(), before + 1);
    phone.shut_down().await;
}

/// A wall clock the test moves, counting how often it was read.
struct TestClock(
    Mutex<chrono::DateTime<chrono::Utc>>,
    std::sync::atomic::AtomicUsize,
);

impl TestClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(chrono::Utc::now()), Default::default()))
    }

    fn pass(&self, days: i64) {
        *self.0.lock().expect("clock") += chrono::TimeDelta::days(days);
    }
}

impl platform_objects::WallClock for TestClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.0.lock().expect("clock")
    }
}

async fn removal(controller: &Controller, workspace: Uuid) -> Value {
    let path = format!("/api/v1/workspaces/{workspace}/recycle-bin");
    let (status, body) = call(controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{body}");
    body
}

async fn told(controller: &Controller, workspace: Uuid, bins: Value) -> Value {
    told_files(controller, workspace, bins, json!([])).await
}

async fn told_files(controller: &Controller, workspace: Uuid, bins: Value, files: Value) -> Value {
    let path = format!("/api/v1/workspaces/{workspace}/recycle-bin/told");
    let body = json!({"bins": bins, "files": files});
    let (status, body) = call(controller, "POST", &path, Some(body)).await;
    assert_eq!(status, 200, "{body}");
    body
}

async fn delete_note(controller: &Controller, workspace: Uuid, record: &str) {
    let path = format!("/api/v1/workspaces/{workspace}/objects/custom:note/records/{record}");
    let (status, body) = call(controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{body}");
    let path = format!("{path}?expected_version={}", body["version"]);
    let (status, body) = call(controller, "DELETE", &path, None).await;
    assert!((200..300).contains(&status), "{status} {body}");
}

async fn in_the_bin(controller: &Controller, workspace: Uuid) -> usize {
    let path = format!("/api/v1/workspaces/{workspace}/objects/custom:note/records?status=deleted");
    let (status, body) = call(controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{body}");
    body["data"].as_array().expect("records").len()
}

/// Waits until the opening's own pass is over: it is the first to read the
/// clock, and holds the workspace until it is done.
async fn opening_pass(controller: &Controller, clock: &TestClock) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while clock.1.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the opening checks the clock");
    controller.empty_recycle_bins().await.expect("pass");
}

/// Three weeks of using the app every week, so the clock never jumps.
async fn three_weeks_and_a_day(controller: &Controller, clock: &TestClock, workspace: Uuid) {
    for days in [7, 7, 7, 1] {
        clock.pass(days);
        removal(controller, workspace).await;
    }
}

/// A local workspace empties its own recycle bins, once the member was told
/// and the date has come (ADR 0055 §5).
#[tokio::test]
async fn a_local_workspace_empties_its_recycle_bins_once_the_date_comes() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    controller.set_wall_clock(clock.clone());
    assert_eq!(controller.empty_recycle_bins().await.expect("none"), None);
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let record = define_and_save(&controller, local.id).await;
    delete_note(&controller, local.id, &record).await;

    // Not told: nothing goes, however long.
    three_weeks_and_a_day(&controller, &clock, local.id).await;
    let pass = controller.empty_recycle_bins().await.expect("pass");
    assert_eq!(pass.expect("open").purged, 0);
    let status = removal(&controller, local.id).await;
    assert_eq!(status["set"], false, "{status}");
    assert_eq!(status["notice"], true);
    assert_eq!(
        status["bins"],
        json!([{"object": "custom:note", "plural_label": "Notes", "records": 1, "restorable": true}])
    );

    // Told: 22 days later the next opening removes it.
    let status = told(&controller, local.id, json!(["custom:note"])).await;
    assert_eq!(status["set"], true, "{status}");
    three_weeks_and_a_day(&controller, &clock, local.id).await;
    controller.close_local().await;
    controller.open_local(local.id).await.expect("open");
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while in_the_bin(&controller, local.id).await > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the opening empties the bin");
    controller.close_local().await;
    phone.shut_down().await;
}

/// The one recycle bin in a workspace kept only on the phone: the day a
/// record goes is the removal date when that is later, and there is none
/// until the member was told (ADR 0056 §6).
#[tokio::test]
async fn a_local_workspace_lists_its_one_recycle_bin() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    controller.set_wall_clock(clock.clone());
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let bin = format!("/api/v1/workspaces/{}/recycle-bin", local.id);
    let (status, types) = call(&controller, "GET", &format!("{bin}/types"), None).await;
    assert_eq!((status, &types["data"]), (200, &json!([])));
    let record = define_and_save(&controller, local.id).await;
    delete_note(&controller, local.id, &record).await;

    let list = format!("{bin}/records");
    let (status, page) = call(&controller, "GET", &list, None).await;
    assert_eq!(status, 200, "{page}");
    let row = page["data"][0].clone();
    assert_eq!(row["id"], json!(record));
    assert_eq!(row["name"], "Call the plumber");
    assert_eq!(
        (&row["object"], &row["label"]),
        (&json!("custom:note"), &json!("Note"))
    );
    assert_eq!(row["deleted_by"]["name"], "Ada", "{row}");
    assert_eq!(row["kept_until"], Value::Null);
    assert_eq!(row["kept_reason"], "no_removal_date");
    assert_eq!(
        (&row["can_restore"], &row["linked"]),
        (&json!(true), &json!(0))
    );
    assert_eq!(row["belongs_to"], Value::Null);
    assert_eq!(page["next_cursor"], Value::Null);
    let (_, types) = call(&controller, "GET", &format!("{bin}/types"), None).await;
    assert_eq!(
        types["data"],
        json!([{"object": "custom:note", "label": "Note", "plural_label": "Notes"}])
    );
    let (_, mine) = call(
        &controller,
        "GET",
        &format!("{list}?type=custom:note&search=PLUMB&deleted_by=me&sort=name&limit=1"),
        None,
    )
    .await;
    assert_eq!(mine["data"][0]["id"], json!(record), "{mine}");

    // Told: 22 days ahead, later than the record's own 15 days.
    let status = told(&controller, local.id, json!(["custom:note"])).await;
    let (_, page) = call(&controller, "GET", &list, None).await;
    let row = &page["data"][0];
    let moment = |value: &Value| {
        chrono::DateTime::parse_from_rfc3339(value.as_str().expect("time")).expect("time")
    };
    assert_eq!(moment(&row["kept_until"]), moment(&status["removes_from"]));
    assert_eq!(row["kept_reason"], Value::Null);
    controller.close_local().await;
    phone.shut_down().await;
}

/// The one member of a workspace kept only on the phone deletes for good
/// and empties the bin as an administrator does with a server, by the
/// phone's own clock and without waiting for the removal date (ADR 0056
/// §5).
#[tokio::test]
async fn a_local_workspace_deletes_for_good_and_empties_its_bin() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    // Behind the real time, so any other clock would show.
    clock.pass(-3);
    controller.set_wall_clock(clock.clone());
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let bin = format!("/api/v1/workspaces/{}/recycle-bin", local.id);
    let notes = format!(
        "/api/v1/workspaces/{}/objects/custom:note/records",
        local.id
    );
    let first = define_and_save(&controller, local.id).await;
    delete_note(&controller, local.id, &first).await;
    let version = |row: &Value| row["version"].clone();
    let (_, page) = call(&controller, "GET", &format!("{bin}/records"), None).await;
    let shown = version(&page["data"][0]);

    // The question, then the deletion, each refusing what it does not know.
    let mut chosen = json!({"object": "custom:note", "id": first, "version": shown});
    let (status, asked) = call(
        &controller,
        "POST",
        &format!("{bin}/delete/preview"),
        Some(json!({"records": [chosen]})),
    )
    .await;
    assert_eq!(status, 200, "{asked}");
    assert_eq!(
        asked,
        json!({"data": [{"object": "custom:note", "id": first, "linked": 0}], "linked": 0})
    );
    let delete = format!("{bin}/delete");
    for body in [
        json!({}),
        json!({"records": [chosen]}),
        json!({"records": [], "all": true}),
    ] {
        let (status, refused) = call(&controller, "POST", &delete, Some(body)).await;
        assert_eq!(
            (status, &refused["code"]),
            (400, &json!("validation.failed")),
            "{refused}"
        );
    }
    chosen["linked"] = json!(0);
    let mut unknown = chosen.clone();
    unknown["id"] = json!("never");
    let request = json!({"records": [chosen, unknown]});
    let (status, done) = call(&controller, "POST", &delete, Some(request.clone())).await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        done,
        json!({
            "data": [
                {"object": "custom:note", "id": first, "deleted": true, "linked": 0},
                {"object": "custom:note", "id": "never", "deleted": false,
                 "error": {"code": "resource.unavailable"}},
            ],
            "deleted": 1,
        })
    );
    // Asked again, as after an answer that never came.
    let (_, again) = call(&controller, "POST", &delete, Some(request)).await;
    assert_eq!(again["deleted"], 0, "{again}");
    assert_eq!(again["data"][0]["error"]["code"], "resource.unavailable");
    assert_eq!(in_the_bin(&controller, local.id).await, 0);

    // Emptying takes what was counted, and leaves what is deleted later.
    let mut others = Vec::new();
    for name in ["Two", "Three", "Later"] {
        let (status, made) = call(&controller, "POST", &notes, Some(json!({"name": name}))).await;
        assert_eq!(status, 201, "{made}");
        others.push(made["id"].as_str().expect("id").to_owned());
    }
    for id in &others[..2] {
        delete_note(&controller, local.id, id).await;
    }
    clock.pass(1);
    let empty = format!("{bin}/empty");
    let (status, asked) = call(&controller, "GET", &empty, None).await;
    assert_eq!(status, 200, "{asked}");
    assert_eq!(
        (
            &asked["count"],
            &asked["linked"],
            &asked["unrestorable"],
            &asked["staying"]
        ),
        (&json!(2), &json!(0), &json!(0), &json!(0)),
        "{asked}"
    );
    clock.pass(1);
    delete_note(&controller, local.id, &others[2]).await;
    let (status, refused) = call(
        &controller,
        "POST",
        &empty,
        Some(json!({"cutoff": asked["cutoff"], "count": 1, "fingerprint": asked["fingerprint"]})),
    )
    .await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("recycle_bin.changed"))
    );
    // Without what stands for the records counted, nothing goes.
    let (status, refused) = call(
        &controller,
        "POST",
        &empty,
        Some(json!({"cutoff": asked["cutoff"], "count": 2})),
    )
    .await;
    assert_eq!(
        (status, &refused["code"]),
        (400, &json!("validation.failed"))
    );
    assert_eq!(refused["errors"][0]["field"], "fingerprint", "{refused}");
    let (status, done) = call(
        &controller,
        "POST",
        &empty,
        Some(json!({"cutoff": asked["cutoff"], "count": 2, "fingerprint": asked["fingerprint"], "cursor": null})),
    )
    .await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        done,
        json!({"deleted": 2, "feature_off": 0, "remaining": 0, "next_cursor": null})
    );
    let (_, page) = call(&controller, "GET", &format!("{bin}/records"), None).await;
    assert_eq!(page["data"][0]["id"], json!(others[2]), "{page}");
    assert_eq!(page["data"].as_array().map(Vec::len), Some(1));
    // The removal date is as it was: none.
    assert_eq!(removal(&controller, local.id).await["set"], false);
    controller.close_local().await;
    phone.shut_down().await;
}

/// Nothing is purged while the phone is locked, and the pass goes on once
/// it is unlocked.
#[tokio::test]
async fn a_locked_phone_empties_no_recycle_bin() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    controller.set_wall_clock(clock.clone());
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    opening_pass(&controller, &clock).await;
    let record = define_and_save(&controller, local.id).await;
    delete_note(&controller, local.id, &record).await;
    told(&controller, local.id, json!(["custom:note"])).await;
    three_weeks_and_a_day(&controller, &clock, local.id).await;

    controller.suspend_local().await;
    let refused = controller.empty_recycle_bins().await;
    assert!(
        matches!(
            refused,
            Err(platform_objects::ObjectError::Conflict(
                "storage.workspace_locked"
            ))
        ),
        "{refused:?}"
    );
    controller.resume_local().await;
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while in_the_bin(&controller, local.id).await > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("unlocking asks for a pass");
    phone.shut_down().await;
}

/// A restored backup has no date and tells the member again before anything
/// goes, however old what is in its bins.
#[tokio::test]
async fn a_restored_backup_tells_the_member_again() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    controller.set_wall_clock(clock.clone());
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let record = define_and_save(&controller, local.id).await;
    delete_note(&controller, local.id, &record).await;
    told(&controller, local.id, json!(["custom:note"])).await;
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    controller.close_local().await;
    controller.delete_local(local.id).await.expect("deleted");

    clock.pass(200);
    let restored = controller
        .restore_backup(&backup.path, backup.recovery_key.as_deref())
        .await
        .expect("restored");
    if controller.bridge().is_none() {
        controller.open_local(restored.id).await.expect("open");
    }
    controller.empty_recycle_bins().await.expect("pass");
    let status = removal(&controller, restored.id).await;
    assert_eq!(status["set"], false, "{status}");
    assert_eq!(status["notice"], true, "{status}");
    assert_eq!(in_the_bin(&controller, restored.id).await, 1);
    controller.close_local().await;
    phone.shut_down().await;
}

/// The workspace's file, opened beside the controller.
fn beside(phone: &Phone, workspace: Uuid) -> Arc<platform_storage::sqlite::SqliteTenantDatabases> {
    let folder = sealed_folder(phone, workspace);
    let databases = platform_device::device_databases(
        folder.parent().expect("a directory"),
        Arc::new(PhoneKeys(phone.local_keys.clone())),
    );
    databases.files().set_protection(Arc::new(Protected));
    databases
}

/// The shell protects the folder of files; without it an iPhone writes none.
struct Protected;

#[async_trait]
impl platform_device::FileProtection for Protected {
    async fn protect(&self, _: &std::path::Path) -> bool {
        true
    }
}

struct NoReference;

#[async_trait]
impl platform_objects::record_files::AttachFile for NoReference {
    async fn attach(
        &mut self,
        _: &mut dyn platform_objects::ObjectTx,
        _: &platform_objects::record_files::RecordFile,
    ) -> Result<(), platform_objects::ObjectError> {
        Ok(())
    }
}

/// Adds a file and its preview to a record, which no route does yet, and
/// answers where the two are. A file `removed` just now is one the record
/// stopped holding. The workspace must be closed: the sweep of an open one
/// spares the files being saved by the same app, which this is not, and
/// would now and then delete one before its row is there.
async fn add_sealed(
    phone: &Phone,
    clock: &TestClock,
    workspace: Uuid,
    record: &str,
    removed: bool,
) -> [PathBuf; 2] {
    use platform_objects::{record_files::RecordFiles, store::SqliteObjectStore, ObjectStore};
    let databases = beside(phone, workspace);
    let pool = databases.pool(workspace).await.expect("pool");
    let record: String = sqlx::query_scalar("SELECT id FROM records WHERE public_id = ?1")
        .bind(record)
        .fetch_one(&pool)
        .await
        .expect("record");
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
    let files = RecordFiles::new(
        store.clone(),
        Arc::new(databases.files().clone()),
        workspace,
    );
    let record = Uuid::parse_str(&record).expect("id");
    let mut pending = files
        .prepare(
            record,
            Uuid::now_v7(),
            b"photo".to_vec(),
            Some(b"small".to_vec()),
        )
        .expect("prepared");
    let saved = files.save(&mut pending, &mut NoReference).await;
    let id = saved.expect("saved").id;
    if removed {
        let now = *clock.0.lock().expect("clock");
        let mut tx = store.begin(workspace).await.expect("tx");
        assert!(tx.set_file_removed(id, Some(now)).await.expect("removed"));
        tx.commit().await.expect("commit");
    }
    databases.close_all().await;
    let folder = sealed_folder(phone, workspace);
    [
        folder.join(id.to_string()),
        folder.join(format!("{id}.preview")),
    ]
}

/// ADR 0055 §5: the phone's purge takes a due record's files and thumbnails,
/// and the files removed 15 days before, but not before the date.
#[tokio::test]
async fn emptying_the_bins_takes_the_files_of_what_goes() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    controller.set_wall_clock(clock.clone());
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let record = define_and_save(&controller, local.id).await;
    let path = format!(
        "/api/v1/workspaces/{}/objects/custom:note/records",
        local.id
    );
    let (status, live) = call(&controller, "POST", &path, Some(json!({"name": "Stays"}))).await;
    assert_eq!(status, 201, "{live}");
    let live = live["id"].as_str().expect("id");
    controller.close_local().await;
    let mut going = Vec::new();
    going.extend(add_sealed(&phone, &clock, local.id, &record, false).await);
    going.extend(add_sealed(&phone, &clock, local.id, live, true).await);
    let staying = add_sealed(&phone, &clock, local.id, live, false).await;
    controller.open_local(local.id).await.expect("open");
    delete_note(&controller, local.id, &record).await;

    // Undated, then dated and not there yet.
    three_weeks_and_a_day(&controller, &clock, local.id).await;
    controller.empty_recycle_bins().await.expect("pass");
    // A page that does not name the removed file sets no date.
    let status = told(&controller, local.id, json!(["custom:note"])).await;
    assert_eq!(status["set"], false, "{status}");
    assert_eq!(
        status["files"],
        json!([{"object": "custom:note", "plural_label": "Notes", "files": 1}])
    );
    let bins = json!(["custom:note"]);
    let status = told_files(&controller, local.id, bins.clone(), bins).await;
    assert_eq!(status["set"], true, "{status}");
    clock.pass(7);
    controller.empty_recycle_bins().await.expect("pass");
    assert!(going.iter().all(|path| path.exists()), "{going:?}");

    three_weeks_and_a_day(&controller, &clock, local.id).await;
    let pass = controller.empty_recycle_bins().await.expect("pass");
    let pass = pass.expect("a workspace is open");
    assert_eq!((pass.purged, pass.files), (1, 2));
    assert_eq!(in_the_bin(&controller, local.id).await, 0);
    assert!(going.iter().all(|path| !path.exists()), "{going:?}");
    assert!(staying.iter().all(|path| path.exists()));
    controller.close_local().await;
    phone.shut_down().await;
}

/// A purge and a sweep that wait for the workspace's file hold up neither a
/// lock, nor a close, nor deleting the workspace, and lose nothing: the
/// phone allows seconds before its files cannot be read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lock_a_close_and_a_wipe_do_not_wait_for_a_purge_and_a_sweep() {
    for step in ["lock", "close", "delete"] {
        let phone = Phone::new();
        let controller = phone.launch().await;
        let clock = TestClock::new();
        controller.set_wall_clock(clock.clone());
        let local = controller
            .create_local("Notebook", "Ada")
            .await
            .expect("created");
        let record = define_and_save(&controller, local.id).await;
        controller.close_local().await;
        let file = add_sealed(&phone, &clock, local.id, &record, false).await;
        controller.open_local(local.id).await.expect("open");
        delete_note(&controller, local.id, &record).await;
        told(&controller, local.id, json!(["custom:note"])).await;
        three_weeks_and_a_day(&controller, &clock, local.id).await;
        controller.close_local().await;
        // What a sweep has to delete.
        let left = file[0].with_file_name(Uuid::now_v7().to_string());
        std::fs::write(&left, "sealed").expect("left behind");

        // Someone else writes for longer than the lock may take. The lock
        // comes with the opening's own purge and sweep under way. The others
        // also wait for what the opening reads, which is let finish.
        let databases = beside(&phone, local.id);
        controller.open_local(local.id).await.expect("open");
        if step != "lock" {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let write = databases.begin(local.id).await.expect("write");
        // The opening's own passes may be done: one of the purge waits now.
        let purge = {
            let controller = controller.clone();
            tokio::spawn(async move { controller.empty_recycle_bins().await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let started = std::time::Instant::now();
        match step {
            "lock" => controller.suspend_local().await,
            "close" => controller.close_local().await,
            _ => controller.delete_local(local.id).await.expect("deleted"),
        }
        let took = started.elapsed();
        assert!(
            took < std::time::Duration::from_millis(3_000),
            "{step}: {took:?}"
        );
        drop(write);
        let _ = purge.await.expect("purge");
        databases.close_all().await;
        if step == "delete" {
            assert!(!file[0].parent().expect("folder").exists());
            phone.shut_down().await;
            continue;
        }
        controller.resume_local().await;
        if step == "close" {
            controller.open_local(local.id).await.expect("open again");
        }
        controller.empty_recycle_bins().await.expect("pass");
        assert_eq!(in_the_bin(&controller, local.id).await, 0, "{step}");
        assert!(file.iter().all(|path| !path.exists()), "{step}");
        controller.close_local().await;
        controller.open_local(local.id).await.expect("open again");
        until("the sweep", || !left.exists()).await;
        controller.close_local().await;
        phone.shut_down().await;
    }
}

/// The member's own emptying takes files and thumbnails with it, and gives
/// way to a lock, a close and deleting the workspace as the purge does:
/// undone, and done when it is asked for again (ADR 0056 §5).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn emptying_the_bin_gives_way_to_a_lock_a_close_and_a_wipe() {
    for step in ["lock", "close", "delete"] {
        let phone = Phone::new();
        let controller = phone.launch().await;
        let clock = TestClock::new();
        controller.set_wall_clock(clock.clone());
        let local = controller
            .create_local("Notebook", "Ada")
            .await
            .expect("created");
        let record = define_and_save(&controller, local.id).await;
        controller.close_local().await;
        let file = add_sealed(&phone, &clock, local.id, &record, false).await;
        controller.open_local(local.id).await.expect("open again");
        // A close also waits for what the opening reads, which is let finish.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        delete_note(&controller, local.id, &record).await;
        clock.pass(1);
        let empty = format!("/api/v1/workspaces/{}/recycle-bin/empty", local.id);
        let (status, asked) = call(&controller, "GET", &empty, None).await;
        assert_eq!((status, &asked["count"]), (200, &json!(1)), "{asked}");
        let batch =
            json!({"cutoff": asked["cutoff"], "count": 1, "fingerprint": asked["fingerprint"]});

        // Someone else writes for longer than the lock may take.
        let databases = beside(&phone, local.id);
        let write = databases.begin(local.id).await.expect("write");
        let emptying = {
            let (controller, empty, batch) = (controller.clone(), empty.clone(), batch.clone());
            tokio::spawn(async move { call(&controller, "POST", &empty, Some(batch)).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let started = std::time::Instant::now();
        match step {
            "lock" => controller.suspend_local().await,
            "close" => controller.close_local().await,
            _ => controller.delete_local(local.id).await.expect("deleted"),
        }
        let took = started.elapsed();
        assert!(
            took < std::time::Duration::from_millis(3_000),
            "{step}: {took:?}"
        );
        let (status, cut) = emptying.await.expect("answer");
        assert_eq!(
            (status, &cut["code"]),
            (409, &json!("storage.workspace_locked")),
            "{step}: {cut}"
        );
        drop(write);
        databases.close_all().await;
        if step == "delete" {
            assert!(!file[0].parent().expect("folder").exists());
            phone.shut_down().await;
            continue;
        }
        assert!(file.iter().all(|path| path.exists()), "{step}");
        controller.resume_local().await;
        if step == "close" {
            controller.open_local(local.id).await.expect("open again");
        }
        assert_eq!(in_the_bin(&controller, local.id).await, 1, "{step}");
        let (status, done) = call(&controller, "POST", &empty, Some(batch)).await;
        assert_eq!((status, &done["deleted"]), (200, &json!(1)), "{done}");
        assert!(file.iter().all(|path| !path.exists()), "{step}");
        controller.close_local().await;
        phone.shut_down().await;
    }
}

/// Records removed before a lock cut the request short are gone, though it
/// did not succeed, so the next automatic backup takes the workspace again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_for_good_that_was_cut_short_is_backed_up() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let record = define_and_save(&controller, local.id).await;
    delete_note(&controller, local.id, &record).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    assert_eq!(backups_in(folder.path()).len(), 1);
    let path = format!(
        "/api/v1/workspaces/{}/objects/custom:note/records?status=deleted",
        local.id
    );
    let (_, binned) = call(&controller, "GET", &path, None).await;
    let version = &binned["data"][0]["version"];
    let body = json!({"records": [
        {"object": "custom:note", "id": record, "version": version, "linked": 0}
    ]});

    let databases = beside(&phone, local.id);
    let write = databases.begin(local.id).await.expect("write");
    let deleting = {
        let controller = controller.clone();
        let path = format!("/api/v1/workspaces/{}/recycle-bin/delete", local.id);
        tokio::spawn(async move { call(&controller, "POST", &path, Some(body)).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    controller.suspend_local().await;
    let (status, cut) = deleting.await.expect("answer");
    assert_eq!(
        (status, &cut["code"]),
        (409, &json!("storage.workspace_locked")),
        "{cut}"
    );
    drop(write);
    databases.close_all().await;
    controller.resume_local().await;
    controller
        .auto_backup(platform_device::auto_backup::BackupTrigger::Background)
        .await
        .expect("background");
    assert_eq!(backups_in(folder.path()).len(), 2);
    controller.close_local().await;
    phone.shut_down().await;
}

/// A purge batch cut short while it commits can have removed records without
/// saying so. The close that cuts it short then backs the workspace up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_purge_cut_short_after_it_committed_is_backed_up() {
    // A pass can also finish in the step that commits; another one is tried.
    for _ in 0..10 {
        let phone = Phone::new();
        let controller = phone.launch().await;
        let clock = TestClock::new();
        controller.set_wall_clock(clock.clone());
        let local = controller
            .create_local("Notebook", "Ada")
            .await
            .expect("created");
        opening_pass(&controller, &clock).await;
        let record = define_and_save(&controller, local.id).await;
        delete_note(&controller, local.id, &record).await;
        told(&controller, local.id, json!(["custom:note"])).await;
        three_weeks_and_a_day(&controller, &clock, local.id).await;
        controller.new_recovery_key().await.expect("key");
        let folder = tempfile::tempdir().expect("folder");
        controller
            .choose_backup_folder(folder_of(folder.path()))
            .await
            .expect("chosen");
        assert_eq!(backups_in(folder.path()).len(), 1);

        // The pass goes on only when polled, until its commit was made.
        let databases = beside(&phone, local.id);
        let pool = databases.pool(local.id).await.expect("pool");
        let mut pass = Box::pin(controller.empty_recycle_bins());
        let mut left = 1_i64;
        let mut finished = false;
        while left > 0 && !finished {
            finished = std::future::poll_fn(|context| {
                std::task::Poll::Ready(pass.as_mut().poll(context).is_ready())
            })
            .await;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            left = sqlx::query_scalar("SELECT count(*) FROM records")
                .fetch_one(&pool)
                .await
                .expect("count");
        }
        assert_eq!(left, 0);
        databases.close_all().await;
        if finished {
            drop(pass);
            phone.shut_down().await;
            continue;
        }
        let close = {
            let controller = controller.clone();
            tokio::spawn(async move { controller.close_local().await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let cut = pass.await.expect("cut short").expect("it was open");
        assert_eq!((cut.purged, cut.complete), (0, false));
        close.await.expect("closed");
        phone.shut_down().await;
        assert_eq!(backups_in(folder.path()).len(), 2);
        return;
    }
    panic!("no pass was cut short after its commit");
}

/// A pass that erases only files, and removes no record, is a change to back
/// up too.
#[tokio::test]
async fn a_purge_of_files_alone_is_backed_up() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let clock = TestClock::new();
    controller.set_wall_clock(clock.clone());
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    let live = define_and_save(&controller, local.id).await;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    opening_pass(&controller, &clock).await;
    controller.close_local().await;
    let file = add_sealed(&phone, &clock, local.id, &live, true).await;
    clock.1.store(0, std::sync::atomic::Ordering::SeqCst);
    controller.open_local(local.id).await.expect("open");
    opening_pass(&controller, &clock).await;
    let status = told_files(&controller, local.id, json!([]), json!(["custom:note"])).await;
    assert_eq!(status["set"], true, "{status}");
    three_weeks_and_a_day(&controller, &clock, local.id).await;
    assert_eq!(backups_in(folder.path()).len(), 1);

    let pass = controller.empty_recycle_bins().await.expect("pass");
    let pass = pass.expect("a workspace is open");
    assert_eq!((pass.purged, pass.files), (0, 1));
    assert!(file.iter().all(|path| !path.exists()));
    controller
        .auto_backup(platform_device::auto_backup::BackupTrigger::Background)
        .await
        .expect("background");
    assert_eq!(backups_in(folder.path()).len(), 2);
    controller.close_local().await;
    phone.shut_down().await;
}

/// Deleting another workspace closes nothing of the open one, so neither its
/// purge nor the member's own emptying of its bin stops for that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_another_workspace_does_not_end_the_open_ones_purge() {
    for by_member in [false, true] {
        let phone = Phone::new();
        let controller = phone.launch().await;
        let clock = TestClock::new();
        controller.set_wall_clock(clock.clone());
        let other = controller
            .create_local("Old", "Ada")
            .await
            .expect("created");
        opening_pass(&controller, &clock).await;
        controller.close_local().await;
        clock.1.store(0, std::sync::atomic::Ordering::SeqCst);
        let local = controller
            .create_local("Notebook", "Ada")
            .await
            .expect("created");
        opening_pass(&controller, &clock).await;
        let record = define_and_save(&controller, local.id).await;
        delete_note(&controller, local.id, &record).await;
        told(&controller, local.id, json!(["custom:note"])).await;
        three_weeks_and_a_day(&controller, &clock, local.id).await;
        let empty = format!("/api/v1/workspaces/{}/recycle-bin/empty", local.id);
        let (status, asked) = call(&controller, "GET", &empty, None).await;
        assert_eq!((status, &asked["count"]), (200, &json!(1)), "{asked}");

        let databases = beside(&phone, local.id);
        let write = databases.begin(local.id).await.expect("write");
        let purge = {
            let controller = controller.clone();
            tokio::spawn(async move {
                if by_member {
                    let batch = json!({
                        "cutoff": asked["cutoff"],
                        "count": 1,
                        "fingerprint": asked["fingerprint"],
                    });
                    let (status, done) = call(&controller, "POST", &empty, Some(batch)).await;
                    assert_eq!((status, &done["deleted"]), (200, &json!(1)), "{done}");
                } else {
                    let pass = controller.empty_recycle_bins().await.expect("pass");
                    let pass = pass.expect("a workspace is open");
                    assert!(pass.complete && pass.purged == 1, "{pass:?}");
                }
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        let delete = {
            let controller = controller.clone();
            tokio::spawn(async move { controller.delete_local(other.id).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        drop(write);
        databases.close_all().await;
        purge.await.expect("the purge went on");
        delete.await.expect("task").expect("deleted");
        assert_eq!(in_the_bin(&controller, local.id).await, 0);
        controller.close_local().await;
        phone.shut_down().await;
    }
}

/// A purge the lock cut short can leave files no key opens: the unlock
/// sweeps them, and does not wait for the next day (ADR 0055 §4).
#[tokio::test]
async fn an_unlock_sweeps_files_no_row_knows() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let local = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("created");
    controller.close_local().await;
    let folder = sealed_folder(&phone, local.id);
    std::fs::create_dir(&folder).expect("folder");
    let at_opening = folder.join(Uuid::now_v7().to_string());
    std::fs::write(&at_opening, "sealed").expect("left behind");
    controller.open_local(local.id).await.expect("open");
    until("the opening's sweep", || !at_opening.exists()).await;

    for _ in 0..2 {
        controller.suspend_local().await;
        let left = folder.join(Uuid::now_v7().to_string());
        std::fs::write(&left, "sealed").expect("left behind");
        controller.resume_local().await;
        until("the unlock's sweep", || !left.exists()).await;
    }
    controller.close_local().await;
    phone.shut_down().await;
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Stands in for the decoder: takes what says it is good, and makes other
/// bytes of it.
struct TestImages;

impl platform_device::SignatureImages for TestImages {
    fn clean(
        &self,
        image: &[u8],
    ) -> Result<platform_objects::CleanImage, platform_objects::ImageRefused> {
        let content = image
            .strip_prefix(PNG)
            .filter(|content| content.starts_with(b"good"))
            .ok_or(platform_objects::ImageRefused)?;
        platform_objects::CleanImage::signature([PNG, b"clean ", content].concat(), (4, 3))
    }
}

/// Protects the folder, and runs what the test asks for first: this is when
/// an image is about to be sealed.
#[derive(Default)]
struct Meanwhile(
    Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Whether it then fails to protect it.
    Mutex<bool>,
);

#[async_trait]
impl platform_device::FileProtection for Meanwhile {
    async fn protect(&self, _: &Path) -> bool {
        let first = self.0.lock().expect("meanwhile").take();
        if let Some(first) = first {
            first();
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        !*self.1.lock().expect("refused")
    }
}

/// A local workspace whose notes hold photos and a signature, which only a
/// test's engine can create, and a note in it.
struct WithFiles {
    phone: Phone,
    controller: Arc<Controller>,
    meanwhile: Arc<Meanwhile>,
    workspace: Uuid,
    /// The path of the note's record.
    note: String,
}

impl WithFiles {
    async fn new() -> Self {
        use platform_objects::{MutationContext, ObjectCaller, ObjectService};
        let phone = Phone::new();
        let controller = phone.launch().await;
        let meanwhile = Arc::new(Meanwhile::default());
        controller.set_file_protection(meanwhile.clone());
        controller.set_signature_images(Arc::new(TestImages));
        let local = controller
            .create_local("Notebook", "Ada")
            .await
            .expect("created");
        let record = define_and_save(&controller, local.id).await;
        let object = format!("/api/v1/workspaces/{}/objects/custom:note", local.id);
        let (_, defined) = call(&controller, "GET", &object, None).await;
        let tracked = json!({"expected_version": defined["version"], "track_history": true});
        let (status, body) = call(&controller, "PATCH", &object, Some(tracked)).await;
        assert_eq!(status, 200, "{body}");
        controller.close_local().await;
        let databases = beside(&phone, local.id);
        let engine = ObjectService::new(
            Arc::new(platform_objects::store::SqliteObjectStore::new(
                databases.clone(),
            )),
            ObjectCaller::new(
                local.id,
                local.owner_id,
                BTreeSet::from([platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned()]),
                vec![local.role_id],
            ),
        )
        .with_file_fields();
        for (name, kind) in [("pictures", "photos"), ("mark", "signature")] {
            let field = json!({"name": name, "label": name, "field_type": kind});
            engine
                .create_field(
                    "custom:note",
                    serde_json::from_value(field).expect("field"),
                    MutationContext::new(Uuid::now_v7()),
                )
                .await
                .expect("field");
        }
        databases.close_all().await;
        controller.open_local(local.id).await.expect("open");
        Self {
            note: format!(
                "/api/v1/workspaces/{}/objects/custom:note/records/{record}",
                local.id
            ),
            phone,
            controller,
            meanwhile,
            workspace: local.id,
        }
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        call(
            &self.controller,
            method,
            &format!("{}{path}", self.note),
            body,
        )
        .await
    }

    async fn sign(&self, content: &str, replaces: Option<&str>) -> (u16, Value) {
        let mut body = signature(&[PNG, content.as_bytes()].concat());
        if let Some(replaces) = replaces {
            body["replaces"] = json!(replaces);
        }
        self.call("POST", "/files/custom:mark", Some(body)).await
    }

    async fn bytes(&self, path: &str) -> http::Response<Vec<u8>> {
        let request = http::Request::builder()
            .method("GET")
            .uri(format!("{}{path}", self.note))
            .body(Vec::new())
            .expect("request");
        let bridge = self.controller.bridge().expect("open");
        bridge.handle(request).await
    }

    /// The id of the signature the note holds.
    async fn mark(&self) -> Option<String> {
        let (status, note) = self.call("GET", "", None).await;
        assert_eq!(status, 200, "{note}");
        note["custom:mark"]["id"].as_str().map(str::to_owned)
    }

    async fn signed(&self) -> String {
        for _ in 0..500 {
            if let Some(mark) = self.mark().await {
                return mark;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the signature was not saved");
    }

    fn sealed(&self) -> usize {
        std::fs::read_dir(sealed_folder(&self.phone, self.workspace))
            .map_or(0, |entries| entries.count())
    }
}

fn signature(image: &[u8]) -> Value {
    use base64::Engine as _;
    let image = base64::engine::general_purpose::STANDARD.encode(image);
    json!({"image": image, "signer": "Maria"})
}

/// ADR 0055 §§6 to 8: a signature through the routes.
#[tokio::test]
async fn a_signature_is_added_shown_replaced_and_followed_through_the_routes() {
    let on = WithFiles::new().await;
    let (status, added) = on.sign("good one", None).await;
    assert_eq!(status, 201, "{added}");
    let first = added["id"].as_str().expect("id").to_owned();
    assert_eq!(on.mark().await.as_deref(), Some(first.as_str()));
    for size in ["", "?size=preview"] {
        let shown = on.bytes(&format!("/files/custom:mark/{first}{size}")).await;
        assert_eq!(shown.status(), 200);
        assert_eq!(shown.body(), &[PNG, b"clean good one"].concat());
        for (name, value) in [
            ("content-type", "image/png"),
            ("x-content-type-options", "nosniff"),
            ("cache-control", "no-store"),
        ] {
            assert_eq!(shown.headers()[name], value);
        }
    }
    let (_, changes) = on.call("GET", "/files/custom:mark/changes", None).await;
    assert_eq!(
        changes,
        json!({"signature": first, "tracked": true, "fields": [], "unrecorded": false})
    );
    let (_, history) = on.call("GET", "/history", None).await;
    assert_eq!(history["data"][0]["version"], 2, "{history}");

    // Another goes in its place only as asked.
    let (status, refused) = on.sign("good two", None).await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("records.signature_changed"))
    );
    assert_eq!(refused["kept"], Value::Null, "it is gone for good");
    let (status, added) = on.sign("good two", Some(&first)).await;
    assert_eq!(status, 201, "{added}");
    let missing = on.bytes(&format!("/files/custom:mark/{first}")).await;
    assert_eq!(missing.status(), 404, "the record holds another");
    let (_, removed) = on.call("GET", "/files/custom:mark/removed", None).await;
    assert_eq!(removed["data"][0]["file"]["id"], json!(first));
    assert_eq!(removed["data"][0]["file"]["signer"], "Maria");
    let shown = on
        .bytes(&format!("/files/custom:mark/removed/{first}"))
        .await;
    assert_eq!(shown.status(), 200);
    for (method, path) in [("POST", "/restore"), ("DELETE", "")] {
        let path = format!("/files/custom:mark/removed/{first}{path}");
        let (status, refused) = on.call(method, &path, None).await;
        assert_eq!(
            (status, &refused["code"]),
            (409, &json!("files.signature_not_restored"))
        );
    }

    // A file that does not open says so and fails nothing else.
    let second = on.mark().await.expect("second");
    std::fs::write(
        sealed_folder(&on.phone, on.workspace).join(&second),
        "changed",
    )
    .expect("damaged");
    let damaged = on.bytes(&format!("/files/custom:mark/{second}")).await;
    let body: Value = serde_json::from_slice(damaged.body()).expect("problem");
    assert_eq!(
        (damaged.status().as_u16(), &body["code"]),
        (404, &json!("files.damaged"))
    );
    assert_eq!(on.mark().await, Some(second.clone()));

    // While the phone is locked nothing is shown.
    on.controller.suspend_local().await;
    let locked = on.bytes(&format!("/files/custom:mark/{second}")).await;
    let body: Value = serde_json::from_slice(locked.body()).expect("problem");
    assert_eq!(
        (locked.status().as_u16(), &body["code"]),
        (409, &json!("storage.workspace_locked"))
    );
    on.controller.resume_local().await;

    // The readable export does not carry files yet, and names none.
    let exports = tempfile::tempdir().expect("dir");
    let exported = on
        .controller
        .export_readable(exports.path())
        .await
        .expect("export");
    let text = String::from_utf8_lossy(&std::fs::read(&exported).expect("zip")).into_owned();
    for secret in [second.as_str(), "Maria"] {
        assert!(!text.contains(secret), "{secret}");
    }
    on.phone.shut_down().await;
}

/// ADR 0055 §6: what the page may send, and what it may not.
#[tokio::test]
async fn the_page_sends_only_a_signature_and_only_a_good_one() {
    let on = WithFiles::new().await;
    let good = signature(&[PNG, b"good"].concat());
    let (status, refused) = on
        .call("POST", "/files/custom:pictures", Some(good.clone()))
        .await;
    assert_eq!(
        (status, &refused["code"]),
        (403, &json!("files.added_by_app_only"))
    );
    for path in ["/files/custom:none", "/files/name", "/files/mark"] {
        let (status, refused) = on.call("POST", path, Some(good.clone())).await;
        assert_eq!(
            (status, &refused["code"]),
            (404, &json!("resource.unavailable"))
        );
    }
    let with = |key: &str, value: Value| {
        let mut body = good.clone();
        body[key] = value;
        body
    };
    let large = signature(&[PNG, b"good", &vec![0; 200 * 1024]].concat());
    for (body, code) in [
        (signature(b"<svg onload='x()'/>"), "files.image_invalid"),
        (signature(PNG), "files.image_invalid"),
        (large, "files.image_invalid"),
        (with("image", json!("not base64")), "files.image_invalid"),
        (with("signer", json!(" ")), "records.file_text_invalid"),
        (
            with("signer", json!("a\u{0}b")),
            "records.file_text_invalid",
        ),
        (
            with("signed_at", json!("2020-01-01T00:00:00Z")),
            "request.invalid",
        ),
        (with("replaces", json!("../x")), "request.invalid"),
        (with("shown_version", json!("1")), "request.invalid"),
        (
            with("shown_version", json!(0)),
            "records.shown_version_invalid",
        ),
        (
            with("shown_version", json!(99)),
            "records.shown_version_invalid",
        ),
        (json!([]), "request.invalid"),
    ] {
        let (status, refused) = on.call("POST", "/files/custom:mark", Some(body)).await;
        assert_eq!(
            (status, &refused["errors"][0]["code"]),
            (400, &json!(code)),
            "{refused}"
        );
    }
    for path in [
        "/files/custom:mark/none",
        "/files/custom:mark/..%2f..%2fx",
        "/files/custom:mark/removed/none",
    ] {
        let answer = on.bytes(path).await;
        assert_eq!(answer.status(), 404, "{path}");
    }
    let wrong = format!("/files/custom:mark/{}?size=huge", Uuid::now_v7());
    assert_eq!(on.bytes(&wrong).await.status(), 400);
    assert_eq!(on.mark().await, None);
    assert_eq!(on.sealed(), 0, "nothing was written");
    on.phone.shut_down().await;
}

/// ADR 0055 §§4 and 7: a photo the app took, asked about before the camera
/// opens and saved without the page.
#[tokio::test]
async fn a_photo_is_added_by_the_app_and_never_by_the_page() {
    use platform_objects::{CleanImage, PhotoSource};
    let on = WithFiles::new().await;
    let record = on.note.rsplit('/').next().expect("record").to_owned();
    let place = |field: &'static str| {
        let (controller, record) = (on.controller.clone(), record.clone());
        async move { controller.photo_place("custom:note", &record, field).await }
    };
    for (field, status, code) in [
        ("custom:mark", 404, "resource.unavailable"),
        ("custom:none", 404, "resource.unavailable"),
    ] {
        let refused = place(field).await.expect_err("refused");
        assert_eq!((refused.status.as_u16(), refused.code()), (status, code));
    }
    let image = |content: &str| {
        let jpeg = [&[0xFF, 0xD8, 0xFF][..], content.as_bytes()].concat();
        CleanImage::photo(jpeg.clone(), jpeg, (4, 3)).expect("photo")
    };
    let open = place("custom:pictures").await.expect("place");
    assert_eq!(open.room(), 20);
    let first = on
        .controller
        .add_photo(&open, image("one"), PhotoSource::Camera)
        .await
        .expect("saved");
    let shown = on
        .bytes(&format!("/files/custom:pictures/{first}?size=preview"))
        .await;
    assert_eq!(shown.status(), 200);
    assert_eq!(shown.headers()["content-type"], "image/jpeg");
    let (_, note) = on.call("GET", "", None).await;
    assert_eq!(note["custom:pictures"][0]["source"], "camera");

    // The phone locks while the camera is open: the photo is kept, takes
    // its place in the field, and is there after the unlock.
    let open = place("custom:pictures").await.expect("place");
    on.controller.suspend_local().await;
    let locked = place("custom:pictures").await.expect_err("locked");
    assert!(locked.body["kept"].is_null());
    let kept = on
        .controller
        .add_photo(&open, image("two"), PhotoSource::Library)
        .await
        .expect_err("kept");
    assert_eq!(kept.code(), "storage.workspace_locked");
    let file = kept.body["kept"].as_str().expect("kept").to_owned();
    let waiting = on.controller.files_waiting();
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].file.to_string(), file);
    on.controller.resume_local().await;
    for _ in 0..500 {
        if on.controller.files_waiting().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let (_, note) = on.call("GET", "", None).await;
    assert_eq!(note["custom:pictures"][1]["id"], json!(file));
    assert_eq!(place("custom:pictures").await.expect("place").room(), 18);

    // A place asked for in a workspace that closed takes nothing in another.
    let open = place("custom:pictures").await.expect("place");
    on.controller.close_local().await;
    let closed = on
        .controller
        .add_photo(&open, image("three"), PhotoSource::Camera)
        .await
        .expect_err("closed");
    assert!(closed.body["kept"].is_null());
    let none = place("custom:pictures").await.expect_err("nothing is open");
    assert_eq!(none.code(), "files.unavailable");
    on.phone.shut_down().await;
}

/// Until a decoder is there, no signature is taken at all.
#[tokio::test]
async fn without_a_decoder_no_signature_is_taken() {
    let on = WithFiles::new().await;
    on.phone.shut_down().await;
    let controller = on.phone.launch().await;
    controller.set_file_protection(Arc::new(Protected));
    controller.open_local(on.workspace).await.expect("open");
    let (status, refused) = call(
        &controller,
        "POST",
        &format!("{}/files/custom:mark", on.note),
        Some(signature(&[PNG, b"good"].concat())),
    )
    .await;
    assert_eq!(
        (status, &refused["code"]),
        (409, &json!("files.unavailable"))
    );
    on.phone.shut_down().await;
}

/// ADR 0055 §4: the phone locks once the image is being sealed and before
/// it is saved. The image is kept, and saved after the unlock.
#[tokio::test]
async fn a_lock_between_the_seal_and_the_save_keeps_the_image_and_saves_it_after() {
    let on = WithFiles::new().await;
    let locking = on.controller.clone();
    *on.meanwhile.0.lock().expect("meanwhile") = Some(Box::new(move || {
        tokio::spawn(async move { locking.suspend_local().await });
    }));
    let (status, kept) = on.sign("good", None).await;
    assert_eq!(
        (status, &kept["code"]),
        (409, &json!("storage.workspace_locked")),
        "{kept}"
    );
    let file = kept["kept"].as_str().expect("it is kept").to_owned();
    assert!(
        sealed_folder(&on.phone, on.workspace).join(&file).exists(),
        "it was sealed before the lock"
    );
    on.controller.resume_local().await;
    assert_eq!(on.signed().await, file);
    let shown = on.bytes(&format!("/files/custom:mark/{file}")).await;
    assert_eq!(shown.body(), &[PNG, b"clean good"].concat());
    on.phone.shut_down().await;
}

/// The same lock, and the member closes the workspace before unlocking: the
/// image is saved when it is opened again. Deleting it drops the image.
#[tokio::test]
async fn an_image_that_waits_outlives_closing_the_workspace() {
    let on = WithFiles::new().await;
    let locking = on.controller.clone();
    *on.meanwhile.0.lock().expect("meanwhile") = Some(Box::new(move || {
        tokio::spawn(async move { locking.suspend_local().await });
    }));
    let (_, kept) = on.sign("good", None).await;
    let file = kept["kept"].as_str().expect("it is kept").to_owned();
    on.controller.close_local().await;
    on.controller.resume_local().await;
    on.controller.open_local(on.workspace).await.expect("open");
    assert_eq!(on.signed().await, file);
    on.phone.shut_down().await;
}

/// Signatures saved one after another while the unlocks ask for sweeps: no
/// sweep takes one, since both use the open workspace's own files.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sweep_of_the_open_workspace_takes_no_signature_being_saved() {
    let on = WithFiles::new().await;
    let controller = on.controller.clone();
    let sweeping = tokio::spawn(async move {
        loop {
            controller.resume_local().await;
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    });
    let mut last: Option<String> = None;
    let mut all = Vec::new();
    for _ in 0..25 {
        let (status, added) = on.sign("good", last.as_deref()).await;
        assert_eq!(status, 201, "{added}");
        let id = added["id"].as_str().expect("id").to_owned();
        all.push(id.clone());
        last = Some(id);
    }
    sweeping.abort();
    let _ = sweeping.await;
    let last = all.pop().expect("one");
    let shown = on.bytes(&format!("/files/custom:mark/{last}")).await;
    assert_eq!(shown.status(), 200);
    for file in all {
        let shown = on
            .bytes(&format!("/files/custom:mark/removed/{file}"))
            .await;
        assert_eq!(shown.status(), 200, "one of those replaced");
    }
    on.phone.shut_down().await;
}

/// The shell could not protect the folder: nothing is written there, and the
/// image is kept until it can be.
#[tokio::test]
async fn an_image_waits_for_a_folder_that_could_not_be_protected() {
    let on = WithFiles::new().await;
    *on.meanwhile.1.lock().expect("refused") = true;
    let (status, kept) = on.sign("good", None).await;
    assert_eq!(
        (status, &kept["code"]),
        (503, &json!("files.unprotected")),
        "{kept}"
    );
    assert_eq!(on.sealed(), 0);
    *on.meanwhile.1.lock().expect("refused") = false;
    on.controller.resume_local().await;
    assert_eq!(on.signed().await, kept["kept"].as_str().expect("kept"));
    on.phone.shut_down().await;
}

/// The same, held still: the image is sealed and its row is refused, as
/// when storage fails, while a sweep goes through the folder. The sweep
/// leaves it, and it is saved once storage works again.
#[tokio::test]
async fn a_sweep_leaves_a_sealed_image_that_waits_for_its_row() {
    let on = WithFiles::new().await;
    let databases = beside(&on.phone, on.workspace);
    let pool = databases.pool(on.workspace).await.expect("pool");
    let run = |sql: &'static str| {
        let pool = pool.clone();
        async move { sqlx::query(sql).execute(&pool).await.expect("trigger") }
    };
    run("CREATE TRIGGER no_files BEFORE INSERT ON record_files \
         BEGIN SELECT RAISE(ABORT, 'storage failed'); END")
    .await;
    let (status, kept) = on.sign("good", None).await;
    assert_eq!(status, 503, "{kept}");
    let file = kept["kept"].as_str().expect("it is kept").to_owned();
    let folder = sealed_folder(&on.phone, on.workspace);
    assert!(folder.join(&file).exists());
    for _ in 0..3 {
        let left = folder.join(Uuid::now_v7().to_string());
        std::fs::write(&left, "sealed").expect("left behind");
        on.controller.resume_local().await;
        until("the sweep", || !left.exists()).await;
    }
    assert!(folder.join(&file).exists(), "a sweep took the image");
    run("DROP TRIGGER no_files").await;
    drop(pool);
    databases.close_all().await;
    on.controller.resume_local().await;
    assert_eq!(on.signed().await, file);
    let shown = on.bytes(&format!("/files/custom:mark/{file}")).await;
    assert_eq!(shown.status(), 200);
    on.phone.shut_down().await;
}

/// ADR 0055 §5: with fields that hold files, what the notice counts, what
/// the list of removed files says and what the purge takes are the same.
#[tokio::test]
async fn the_notice_the_list_and_the_purge_agree_on_a_replaced_signature() {
    let on = WithFiles::new().await;
    let clock = TestClock::new();
    on.controller.set_wall_clock(clock.clone());
    // The clock is read as a workspace opens.
    on.controller.close_local().await;
    on.controller.open_local(on.workspace).await.expect("open");
    let (_, added) = on.sign("good one", None).await;
    let first = added["id"].as_str().expect("id").to_owned();
    on.sign("good two", Some(&first)).await;
    let status = removal(&on.controller, on.workspace).await;
    assert_eq!(status["files"][0]["files"], 1, "{status}");
    let list = || async { on.call("GET", "/files/custom:mark/removed", None).await.1 };
    assert_eq!(list().await["data"][0]["erased_from"], Value::Null);
    let status = told_files(
        &on.controller,
        on.workspace,
        json!([]),
        json!(["custom:note"]),
    )
    .await;
    assert_eq!(status["set"], true, "{status}");
    assert!(list().await["data"][0]["erased_from"].is_string());
    assert_eq!(on.sealed(), 2);
    for _ in 0..23 {
        clock.pass(1);
        on.controller.empty_recycle_bins().await.expect("pass");
    }
    assert_eq!(list().await["data"], json!([]));
    assert_eq!(on.sealed(), 1, "only the one it holds");
    let held = on.mark().await.expect("held");
    let shown = on.bytes(&format!("/files/custom:mark/{held}")).await;
    assert_eq!(shown.status(), 200);
    on.phone.shut_down().await;
}

/// ADR 0055 §5: what the question before a field is deleted has to say.
#[tokio::test]
async fn the_page_is_told_how_many_files_go_with_a_field() {
    let on = WithFiles::new().await;
    let (_, added) = on.sign("good one", None).await;
    let first = added["id"].as_str().expect("id").to_owned();
    // The replaced one waits to be erased already.
    on.sign("good two", Some(&first)).await;
    let object = format!("/api/v1/workspaces/{}/objects/custom:note", on.workspace);
    let ask = |field: &'static str| {
        let path = format!("{object}/fields/{field}/delete/preview");
        let controller = on.controller.clone();
        async move { call(&controller, "GET", &path, None).await }
    };
    assert_eq!(
        ask("custom:mark").await,
        (200, json!({"files": 1, "quick_actions": 0}))
    );
    assert_eq!(
        ask("custom:pictures").await,
        (200, json!({"files": 0, "quick_actions": 0}))
    );
    let (status, missing) = ask("custom:none").await;
    assert_eq!(
        (status, &missing["code"]),
        (404, &json!("resource.unavailable"))
    );

    // It only tells: the field is there still, and the deletion checks for
    // itself.
    let (_, defined) = call(&on.controller, "GET", &object, None).await;
    let version = defined["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .find(|field| field["api_name"] == "custom:mark")
        .expect("mark")["version"]
        .as_i64()
        .expect("version");
    let delete = |version: i64| format!("{object}/fields/custom:mark?expected_version={version}");
    let (status, stale) = call(&on.controller, "DELETE", &delete(version + 1), None).await;
    assert_eq!(status, 409, "{stale}");

    // A field its reader may not read is not counted for them.
    let hidden = json!({"expected_version": version, "read_permission": "notes.secret.read"});
    let field = format!("{object}/fields/custom:mark");
    let (status, body) = call(&on.controller, "PATCH", &field, Some(hidden)).await;
    assert_eq!(status, 200, "{body}");
    let (status, refused) = ask("custom:mark").await;
    assert_eq!(
        (status, &refused["code"]),
        (403, &json!("auth.permission_denied")),
        "{refused}"
    );
    on.phone.shut_down().await;
}

/// The buttons on a record page come from this list (ADR 0041): on a phone
/// with no server it answered 403, and the page showed none. It is the
/// engine's own answer, as on a server, so a plugin that is off offers
/// nothing.
#[tokio::test]
async fn a_standalone_workspace_lists_a_plugins_quick_actions_only_while_it_is_on() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local_with("Tuga", "Ada Lovelace", &every_plugin())
        .await
        .expect("created");
    let visits = format!(
        "/api/v1/workspaces/{}/objects/platform.fieldservice:visit/quick-actions",
        created.id
    );
    let (status, listed) = call(&controller, "GET", &visits, None).await;
    assert_eq!(status, 200, "{listed}");
    let names: Vec<&str> = listed["data"]
        .as_array()
        .expect("data")
        .iter()
        .filter_map(|action| action["name"].as_str())
        .collect();
    for name in ["on_my_way", "start", "done"] {
        assert!(names.contains(&name), "{name}: {names:?}");
    }

    controller
        .set_local_plugins(&[("platform.fieldservice".into(), false)])
        .await
        .expect("turned off");
    let (status, hidden) = call(&controller, "GET", &visits, None).await;
    assert_eq!(status, 404, "{hidden}");
    phone.shut_down().await;
}

/// The question before a delete says when the last backup was made (ADR
/// 0024, "Automatic backups"): the newest the device knows of, automatic or
/// saved by hand. Deleting leaves the files in the folder.
#[tokio::test]
async fn a_local_workspace_knows_when_its_last_backup_was_made_and_deleting_leaves_them() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, created.id).await;
    let last = || async {
        let listed = controller.local_workspaces().await.expect("list");
        listed.first().and_then(LocalWorkspace::last_backup_at)
    };
    assert_eq!(last().await, None);

    // Made, but not saved anywhere yet: the member has no backup.
    let exports = tempfile::tempdir().expect("dir");
    let made = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    assert_eq!(last().await, None);
    controller.backup_saved(&made).await.expect("kept");
    let by_hand = last().await.expect("known");
    assert!(by_hand <= chrono::Utc::now());

    // An automatic one made later is the last one, also once they are off.
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    let automatic = last().await.expect("known");
    assert!(automatic > by_hand);
    controller.stop_backups().await.expect("off");
    assert_eq!(last().await, Some(automatic));
    // An older one kept late changes nothing.
    controller.backup_saved(&made).await.expect("kept");
    assert_eq!(last().await, Some(automatic));

    controller.close_local().await;
    controller.delete_local(created.id).await.expect("deleted");
    assert_eq!(backups_in(folder.path()).len(), 1);
    assert!(made.path.exists());
    assert_eq!(
        controller.backup_saved(&made).await,
        Err(LocalError::NotFound)
    );

    // Restored, it knows the backup it came from, and nothing else.
    let recovery = made.recovery_key.clone().expect("recovery key");
    controller
        .restore_backup(&made.path, Some(&recovery))
        .await
        .expect("restored");
    assert_eq!(last().await, Some(by_hand));
    phone.shut_down().await;
}

/// A new local workspace stores no time zone, so it runs in the phone's own
/// one, and a phone number typed without its country code is read there.
#[tokio::test]
async fn a_new_local_workspace_takes_the_devices_own_time_zone() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let path = format!(
        "/api/v1/workspaces/{}/objects/workspace-settings",
        created.id
    );
    let (status, settings) = call(&controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{settings}");
    assert_eq!(settings["time_zone"], Value::Null);
    assert_eq!(
        settings["effective_time_zone"],
        platform_objects::system_time_zone().name()
    );
    phone.shut_down().await;
}

/// What the device keeps for the workspace `id`, as it stores it.
async fn kept(controller: &Controller, id: Uuid) -> Value {
    let listed = controller.local_workspaces().await.expect("list");
    let local = listed.iter().find(|local| local.id == id).expect("listed");
    serde_json::to_value(local).expect("json")
}

/// Whether the device knows that the last backup needs an earlier recovery
/// key than the workspace's own.
async fn needs_earlier_key(controller: &Controller, id: Uuid) -> bool {
    let listed = controller.local_workspaces().await.expect("list");
    let local = listed.iter().find(|local| local.id == id).expect("listed");
    local.last_backup_needs_earlier_key()
}

/// A clock that was ahead must not hide the backups made after it was set
/// right: a date still to come is no backup's.
#[tokio::test]
async fn a_backup_dated_in_the_future_hides_no_later_one() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let ahead = chrono::Utc::now() + chrono::Duration::days(1500);
    let mut list = phone.local_workspaces.load().await.expect("list");
    list[0].exported_at = Some(ahead);
    list[0].auto_backup = Some(platform_device::auto_backup::AutoBackup {
        last_backup_at: Some(ahead),
        ..Default::default()
    });
    phone.local_workspaces.save(&list).await.expect("saved");
    let last = || async {
        let listed = controller.local_workspaces().await.expect("list");
        listed.first().and_then(LocalWorkspace::last_backup_at)
    };
    assert_eq!(last().await, None);
    let status = controller.backup_status().await.expect("status");
    assert_eq!(status.last_backup_at, None);

    let exports = tempfile::tempdir().expect("dir");
    let made = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    controller.backup_saved(&made).await.expect("kept");
    assert!(last().await.is_some_and(|at| at <= chrono::Utc::now()));
    let kept = kept(&controller, created.id).await;
    assert!(
        kept["exported_at"].as_str().expect("date") < ahead.to_rfc3339().as_str(),
        "{kept}"
    );
    phone.shut_down().await;
}

/// The sheet can outlast the workspace that was open: what it saved counts
/// for the workspace it is of.
#[tokio::test]
async fn a_saved_backup_counts_for_its_own_workspace() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let first = controller.create_local("One", "Ada").await.expect("first");
    controller.close_local().await;
    let second = controller.create_local("Two", "Ada").await.expect("second");
    let exports = tempfile::tempdir().expect("dir");
    let made = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    controller.close_local().await;
    controller.open_local(first.id).await.expect("open");
    controller.backup_saved(&made).await.expect("kept");
    assert!(kept(&controller, first.id).await["exported_at"].is_null());
    assert!(kept(&controller, second.id).await["exported_at"].is_string());
    phone.shut_down().await;
}

/// A backup opens only with the recovery key it was made under. Once that
/// is replaced, the device says so, a fact and nothing about either key,
/// until there is a backup under the new one.
#[tokio::test]
async fn the_last_backup_needs_the_earlier_key_until_there_is_one_under_the_new_key() {
    use platform_device::auto_backup::BackupTrigger;
    use std::sync::atomic::Ordering::SeqCst;
    let phone = Phone::new();
    let controller = phone.launch().await;
    let created = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let id = created.id;
    // No backup yet, so a new key leaves none behind.
    controller.new_recovery_key().await.expect("key");
    controller.new_recovery_key().await.expect("key");
    assert!(!needs_earlier_key(&controller, id).await);

    let exports = tempfile::tempdir().expect("dir");
    let made = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    controller.backup_saved(&made).await.expect("kept");
    assert!(!needs_earlier_key(&controller, id).await);
    controller.new_recovery_key().await.expect("new key");
    assert!(needs_earlier_key(&controller, id).await);
    // One made under the new key counts once it is saved, not before.
    let newer = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    assert!(needs_earlier_key(&controller, id).await);
    controller.backup_saved(&newer).await.expect("kept");
    assert!(!needs_earlier_key(&controller, id).await);

    // Made under this key and saved after it was replaced: the last one,
    // under the earlier key.
    let late = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    controller.new_recovery_key().await.expect("new key");
    controller.backup_saved(&late).await.expect("kept");
    assert!(needs_earlier_key(&controller, id).await);

    // An automatic backup clears it, and a new key makes the next one due
    // at once: no change, and no day to wait for.
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    assert!(!needs_earlier_key(&controller, id).await);
    controller
        .auto_backup(BackupTrigger::Changed)
        .await
        .expect("asked");
    assert_eq!(backups_in(folder.path()).len(), 1);
    controller.new_recovery_key().await.expect("new key");
    assert!(needs_earlier_key(&controller, id).await);
    controller
        .auto_backup(BackupTrigger::Changed)
        .await
        .expect("asked");
    assert_eq!(backups_in(folder.path()).len(), 2);
    assert!(!needs_earlier_key(&controller, id).await);

    // Replaced while a backup is on its way to a slow folder.
    phone.folders.held.store(true, SeqCst);
    let writing = {
        let controller = controller.clone();
        tokio::spawn(async move { controller.auto_backup(BackupTrigger::Chosen).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    controller.new_recovery_key().await.expect("new key");
    phone.folders.held.store(false, SeqCst);
    phone.folders.release.notify_one();
    writing.await.expect("joined").expect("written");
    assert_eq!(backups_in(folder.path()).len(), 3);
    assert!(needs_earlier_key(&controller, id).await);

    // If the device cannot keep the fact, the key is not replaced.
    let key = controller.backup_key_id().await.expect("id");
    let mut list = phone.local_workspaces.load().await.expect("list");
    let mut entry = serde_json::to_value(&list[0]).expect("json");
    entry["last_backup_earlier_key"] = json!(false);
    list[0] = serde_json::from_value(entry).expect("entry");
    phone.local_workspaces.save(&list).await.expect("saved");
    phone.local_workspaces.refuse_saves.store(true, SeqCst);
    assert!(controller.new_recovery_key().await.is_err());
    phone.local_workspaces.refuse_saves.store(false, SeqCst);
    assert_eq!(controller.backup_key_id().await.expect("id"), key);
    phone.shut_down().await;
}

/// A backup's manifest is read as another person's: whatever it claims,
/// each device's own choices start off, and its date is not after today.
#[tokio::test]
async fn a_restored_workspace_starts_with_every_device_choice_off() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let recovery = platform_device::backup::RecoveryKey::generate().expect("key");
    let key_id = recovery.backup_key().expect("derive").id;
    let mut manifest = manifest_for(&key_id, "0a0b0c0d");
    manifest["made_at"] = json!("2031-01-01T09:00:00Z");
    let claims = json!({
        "opened_at": "2026-12-01T09:00:00Z",
        "auto_backup": {"last_backup_at": "2026-12-01T09:00:00Z", "pending": true},
        "arrival": {"on": true},
        "activity": {"on": ["example.trips:visit"]},
        "reminders": {"on": ["example.trips:next_visit"]},
        "ways_from_here": true,
        "exported_at": "2031-01-01T09:00:00Z",
        "last_backup_earlier_key": true,
    });
    for (name, value) in claims.as_object().expect("object") {
        manifest["workspace"][name] = value.clone();
    }
    let directory = tempfile::tempdir().expect("dir");
    let source = crafted_backup(directory.path(), &recovery.display(), manifest).await;
    let restored = controller
        .restore_backup(&source, Some(&recovery.display()))
        .await
        .expect("restored");
    let all_off = async |when: &str| {
        let kept = kept(&controller, restored.id).await;
        for name in claims.as_object().expect("object").keys() {
            if name != "exported_at" {
                assert!(kept[name].is_null(), "{when}, {name}: {kept}");
            }
        }
    };
    all_off("restored").await;
    // Nor does it when the backup only puts the workspace back in the list.
    phone.local_workspaces.inner.save(&[]).await.expect("lost");
    let again = controller
        .restore_backup(&source, Some(&recovery.display()))
        .await;
    assert_eq!(again.err(), Some(LocalError::Found));
    all_off("listed again").await;
    let last = restored.last_backup_at().expect("the one it came from");
    assert!(last <= chrono::Utc::now());
    assert!(chrono::Utc::now() - last < chrono::Duration::minutes(5));
    phone.shut_down().await;
}

/// A backup says when it was made itself; when others were is this
/// device's own.
#[tokio::test]
async fn a_backups_manifest_holds_no_other_backups_date() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    let first = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    controller.backup_saved(&first).await.expect("kept");
    let recovery = controller.new_recovery_key().await.expect("new key");
    let second = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    let key = platform_device::backup::RecoveryKey::parse(&recovery)
        .expect("key")
        .backup_key()
        .expect("derive");
    // As the app reads one: its files have tables of the device's own too.
    let files =
        platform_device::device_databases(exports.path().join("read"), Arc::new(MemoryKeys::new()));
    let manifest = files
        .read_copy_manifest(&second.path, &key.key)
        .await
        .expect("manifest");
    let manifest: Value = serde_json::from_str(&manifest).expect("json");
    assert!(manifest["made_at"].is_string());
    for name in ["exported_at", "last_backup_earlier_key"] {
        assert!(manifest["workspace"][name].is_null(), "{name}: {manifest}");
    }
    phone.shut_down().await;
}

/// A backup on its way when the key is replaced is under the earlier key,
/// however it ends: it never passes for one that the new key opens, even
/// where the keys cannot be read as it finishes.
#[tokio::test]
async fn a_backup_finishing_after_a_new_recovery_key_still_needs_the_earlier_one() {
    use platform_device::auto_backup::BackupTrigger;
    use std::sync::atomic::Ordering::SeqCst;
    let phone = Phone::new();
    let controller = phone.launch().await;
    let id = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create")
        .id;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    phone.folders.held.store(true, SeqCst);
    // The very first backup: none is known yet as the key is replaced.
    let writing = {
        let controller = controller.clone();
        let folder = folder_of(folder.path());
        tokio::spawn(async move { controller.choose_backup_folder(folder).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    controller.new_recovery_key().await.expect("new key");
    phone.backup_keys.refuse_reads_after_put.store(true, SeqCst);
    phone.folders.held.store(false, SeqCst);
    phone.folders.release.notify_one();
    writing.await.expect("joined").expect("written");
    phone
        .backup_keys
        .refuse_reads_after_put
        .store(false, SeqCst);
    assert_eq!(backups_in(folder.path()).len(), 1);
    assert!(needs_earlier_key(&controller, id).await);
    controller
        .auto_backup(BackupTrigger::Changed)
        .await
        .expect("asked");
    assert_eq!(backups_in(folder.path()).len(), 2);
    assert!(!needs_earlier_key(&controller, id).await);
    phone.shut_down().await;
}

/// A new key's backup is of the workspace whose key it is, once.
#[tokio::test]
async fn a_new_recovery_keys_backup_runs_once_and_for_its_own_workspace() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let id = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create")
        .id;
    controller.new_recovery_key().await.expect("key");
    let folder = tempfile::tempdir().expect("folder");
    controller
        .choose_backup_folder(folder_of(folder.path()))
        .await
        .expect("chosen");
    let (of, _) = controller.replace_recovery_key().await.expect("new key");
    assert_eq!(of, id);
    // Asked for another workspace, closed since: this one is left alone.
    controller.back_up_under_new_key(Uuid::now_v7());
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 1);
    assert!(needs_earlier_key(&controller, id).await);
    for _ in 0..3 {
        controller.back_up_under_new_key(id);
    }
    controller.backups_written().await;
    assert_eq!(backups_in(folder.path()).len(), 2);
    assert!(!needs_earlier_key(&controller, id).await);
    phone.shut_down().await;
}

impl Phone {
    /// `work` on a launched app, which the phone ends at `step`.
    async fn ended_at<T: Send + 'static>(
        &self,
        step: &'static str,
        work: impl AsyncFnOnce(Arc<Controller>) -> T,
    ) {
        let controller = self.launch().await;
        *self.stop.step.lock().expect("step") = Some(step);
        tokio::select! {
            biased;
            () = self.stop.reached.notified() => {}
            _ = work(controller) => panic!("never came to: {step}"),
        }
        self.shut_down().await;
    }
}

/// A backup of a workspace with one note, and its recovery key.
async fn a_backup() -> (tempfile::TempDir, PathBuf, String, Uuid) {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let made = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    define_and_save(&controller, made.id).await;
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    phone.shut_down().await;
    let recovery = backup.recovery_key.expect("recovery key");
    (exports, backup.path, recovery, made.id)
}

/// How many notes the workspace holds, opened as the member would.
async fn notes(controller: &Controller, workspace: Uuid) -> usize {
    controller.open_local(workspace).await.expect("opens");
    let path = format!("/api/v1/workspaces/{workspace}/objects/custom:note/records");
    let (status, body) = call(controller, "GET", &path, None).await;
    assert_eq!(status, 200, "{body}");
    body["data"].as_array().expect("records").len()
}

/// iOS may end the app at any step of a restore. The next try succeeds,
/// whether the app was launched in between with the list at hand or not.
#[tokio::test]
async fn a_restore_the_phone_ended_can_be_made_again() {
    let (_exports, backup, recovery, id) = a_backup().await;
    for step in ["before the key", "after the key", "before the list"] {
        for list_at_launch in [true, false] {
            let phone = Phone::new();
            let restore = async |controller: Arc<Controller>| {
                controller.restore_backup(&backup, Some(&recovery)).await
            };
            phone.ended_at(step, restore).await;
            let refuse = &phone.local_workspaces.refuse_loads;
            refuse.store(!list_at_launch, std::sync::atomic::Ordering::SeqCst);
            let next = phone.launch().await;
            refuse.store(false, std::sync::atomic::Ordering::SeqCst);
            if list_at_launch {
                assert!(phone.local_keys.is_empty(), "{step}: a key is left");
                assert!(phone.local_files(id).is_empty(), "{step}: a file is left");
            }
            next.restore_backup(&backup, Some(&recovery))
                .await
                .unwrap_or_else(|error| panic!("{step}, {list_at_launch}: {error}"));
            assert_eq!(notes(&next, id).await, 1, "{step}");
            assert_eq!(next.local_workspaces().await.expect("list").len(), 1);
            phone.shut_down().await;
        }
    }
    // Ended just after it was listed, it is restored, and stays.
    let phone = Phone::new();
    let restore = async |controller: Arc<Controller>| {
        controller.restore_backup(&backup, Some(&recovery)).await
    };
    phone.ended_at("after the list", restore).await;
    for _ in 0..2 {
        let next = phone.launch().await;
        assert_eq!(notes(&next, id).await, 1);
        phone.shut_down().await;
    }
}

/// The same between the steps, while the file is being written.
#[tokio::test]
async fn a_restore_ended_at_any_moment_can_be_made_again() {
    let (_exports, backup, recovery, id) = a_backup().await;
    let mut ended = 0;
    for moment in 0..40 {
        let phone = Phone::new();
        let controller = phone.launch().await;
        let restore = controller.restore_backup(&backup, Some(&recovery));
        let within = std::time::Duration::from_millis(moment * 4);
        let finished = tokio::time::timeout(within, restore).await.is_ok();
        phone.shut_down().await;
        phone.writes_ended().await;
        let next = phone.launch().await;
        if next.local_workspaces().await.expect("list").is_empty() {
            assert!(!finished);
            ended += 1;
            next.restore_backup(&backup, Some(&recovery))
                .await
                .unwrap_or_else(|error| panic!("after {within:?}: {error}"));
        }
        assert_eq!(notes(&next, id).await, 1, "after {within:?}");
        phone.shut_down().await;
    }
    assert!(ended > 0, "no restore was ended");
}

/// Creating has the same steps. Its workspace has a new id each time, so
/// nothing is in the way, but what was made is cleared.
#[tokio::test]
async fn a_workspace_whose_creation_the_phone_ended_leaves_nothing() {
    for step in ["before the key", "after the key", "before the list"] {
        let phone = Phone::new();
        let create =
            async |controller: Arc<Controller>| controller.create_local("Notebook", "Ada").await;
        phone.ended_at(step, create).await;
        let next = phone.launch().await;
        assert!(phone.local_keys.is_empty(), "{step}: a key is left");
        let local = phone.directory.path().join("local");
        let left = std::fs::read_dir(&local).map_or(0, Iterator::count);
        assert_eq!(left, 0, "{step}");
        next.create_local("Notebook", "Ada").await.expect("create");
        phone.shut_down().await;
    }
}

/// A workspace the list has lost may be the only copy of the member's work,
/// or what an earlier version was ended in the middle of restoring: only the
/// member can tell. A launch leaves it alone, and a restore lists it again,
/// to open, or to delete before the backup is restored.
#[tokio::test]
async fn a_restore_lists_an_unlisted_workspace_with_data_again() {
    let phone = Phone::new();
    let controller = phone.launch().await;
    let made = controller
        .create_local("Notebook", "Ada")
        .await
        .expect("create");
    let exports = tempfile::tempdir().expect("dir");
    let backup = controller
        .export_backup(exports.path())
        .await
        .expect("backup");
    define_and_save(&controller, made.id).await;
    phone.shut_down().await;
    phone.local_workspaces.inner.save(&[]).await.expect("lost");

    let next = phone.launch().await;
    assert!(next.local_workspaces().await.expect("list").is_empty());
    let restore = async || next.restore_backup(&backup.path, None).await.err();
    // The keystore does not answer, or the phone is locked: that says
    // nothing about the file, so it stays, as its key does.
    let local = phone.directory.path().join("local");
    let file = local.join(format!("{}.sqlite", made.id));
    let before = std::fs::read(&file).expect("file");
    let key = phone.local_keys.existing(made.id).await.expect("read");
    let key = *key.expect("key").as_bytes();
    let refused = async |why: &str| {
        let error = restore().await.expect("refused");
        assert_eq!(error.code(), "local.storage_unavailable", "{why}: {error}");
        assert!(std::fs::read(&file).expect("file") == before, "{why}");
        let kept = phone.local_keys.existing(made.id).await.expect("read");
        assert_eq!(kept.expect("key").as_bytes(), &key, "{why}");
        assert!(next.local_workspaces().await.expect("list").is_empty());
    };
    let no_keys = &phone.stop.no_keys;
    no_keys.store(true, std::sync::atomic::Ordering::SeqCst);
    refused("no keystore").await;
    no_keys.store(false, std::sync::atomic::Ordering::SeqCst);
    next.suspend_local().await;
    refused("locked").await;
    next.resume_local().await;

    // The list cannot be saved: nothing else changes.
    let refuse = &phone.local_workspaces.refuse_saves;
    refuse.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(restore().await, Some(LocalError::Storage(_))));
    refuse.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(restore().await, Some(LocalError::Found));
    let listed = next.local_workspaces().await.expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].id, listed[0].owner_id, listed[0].name.as_str()),
        (made.id, made.owner_id, "Notebook")
    );
    assert_eq!(restore().await, Some(LocalError::AlreadyHere));
    assert_eq!(notes(&next, made.id).await, 1, "the member's work is gone");
    next.close_local().await;
    next.delete_local(made.id).await.expect("deleted");
    next.restore_backup(&backup.path, Some(&backup.recovery_key.expect("key")))
        .await
        .expect("restored");
    phone.shut_down().await;
}

/// The phone's keys, whose first answer waits until the test lets it go.
struct LateKeys {
    keys: Arc<MemoryLocalKeys>,
    asked: tokio::sync::Notify,
    go: tokio::sync::Notify,
}

#[async_trait]
impl DatabaseKeys for LateKeys {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        self.asked.notify_one();
        self.go.notified().await;
        let found = self.keys.existing(tenant_id).await?;
        found.ok_or(KeyError::Unavailable)
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        self.keys.destroy(tenant_id).await
    }
}

/// An opening the keystore held up is given up once the workspace is
/// deleted, and destroys its key. Not the one a restore made meanwhile.
#[tokio::test]
async fn an_opening_left_over_from_a_delete_leaves_a_restore_its_key() {
    let (_exports, backup, recovery, id) = a_backup().await;
    let phone = Phone::new();
    let keys = Arc::new(LateKeys {
        keys: phone.local_keys.clone(),
        asked: tokio::sync::Notify::new(),
        go: tokio::sync::Notify::new(),
    });
    let short = std::time::Duration::from_millis(50);
    let left_over = Arc::new(
        platform_storage::sqlite::SqliteTenantDatabases::new(
            phone.directory.path().join("local"),
            &[],
        )
        .with_keys(keys.clone())
        .waiting_at_most(short, short),
    );
    let opening = {
        let left_over = left_over.clone();
        tokio::spawn(async move { left_over.create(id).await.map(|_| ()) })
    };
    keys.asked.notified().await;
    left_over.wipe(id).await.expect("deleted");

    // As far as the key, before the backup is read.
    phone
        .ended_at("after the key", async |controller| {
            controller.restore_backup(&backup, Some(&recovery)).await
        })
        .await;
    keys.go.notify_one();
    assert!(opening.await.expect("task").is_err());
    assert!(phone.local_keys.holds(id), "the new key was destroyed");
}

/// What an earlier version was ended in the middle of writing: the file
/// under the workspace's key, with the journal of the open transaction.
async fn half_restored(phone: &Phone, id: Uuid) {
    use sqlx::{ConnectOptions as _, Connection as _};
    phone.local_keys.create(id).await.expect("key");
    let key = phone.local_keys.existing(id).await.expect("read");
    let hex: String = key
        .expect("key")
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let scratch = tempfile::tempdir().expect("dir");
    let made = scratch.path().join("made.sqlite");
    let mut file = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(&made)
        .create_if_missing(true)
        .pragma("key", format!("\"x'{hex}'\""))
        // So small that pages are written before the commit.
        .pragma("cache_size", "2")
        .connect()
        .await
        .expect("made");
    let mut tx = file.begin().await.expect("begin");
    for statement in [
        "CREATE TABLE records (body TEXT NOT NULL)",
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 2000) \
         INSERT INTO records SELECT hex(randomblob(200)) FROM n",
    ] {
        sqlx::query(statement)
            .execute(&mut *tx)
            .await
            .expect(statement);
    }
    let local = phone.directory.path().join("local");
    std::fs::create_dir_all(&local).expect("directory");
    for suffix in ["", "-journal"] {
        let from = scratch.path().join(format!("made.sqlite{suffix}"));
        let copied = std::fs::copy(from, local.join(format!("{id}.sqlite{suffix}")));
        assert!(copied.expect("copied") > 0, "nothing in {suffix}");
    }
    tx.rollback().await.expect("rolled back");
    file.close().await.expect("closed");
}

#[tokio::test]
async fn a_restore_begins_again_over_a_file_written_in_part() {
    let (_exports, backup, recovery, id) = a_backup().await;
    let phone = Phone::new();
    half_restored(&phone, id).await;
    let controller = phone.launch().await;
    assert!(phone.local_keys.holds(id), "a launch cannot tell");
    controller
        .restore_backup(&backup, Some(&recovery))
        .await
        .expect("restored");
    assert_eq!(notes(&controller, id).await, 1);
    phone.shut_down().await;
}

/// A file its key does not open stays, and the member is not told to delete
/// a workspace they cannot see.
#[tokio::test]
async fn a_file_that_does_not_open_stops_a_restore_and_stays() {
    let (_exports, backup, recovery, id) = a_backup().await;
    let phone = Phone::new();
    phone.local_keys.create(id).await.expect("key");
    let local = phone.directory.path().join("local");
    std::fs::create_dir_all(&local).expect("directory");
    let file = local.join(format!("{id}.sqlite"));
    std::fs::write(&file, [7_u8; 8192]).expect("file");
    let controller = phone.launch().await;
    assert_eq!(
        controller
            .restore_backup(&backup, Some(&recovery))
            .await
            .err(),
        Some(LocalError::FilesUnreadable)
    );
    assert_eq!(std::fs::read(&file).expect("kept"), [7_u8; 8192]);
    assert!(phone.local_keys.holds(id));
    assert!(controller
        .local_workspaces()
        .await
        .expect("list")
        .is_empty());
    phone.shut_down().await;
}

/// A mark that cannot be made stops a restore before it makes anything; one
/// that cannot be removed stops the workspace from opening, since a later
/// launch could take it for unfinished.
#[tokio::test]
async fn a_mark_that_cannot_be_made_or_removed_stops_the_work() {
    let (_exports, backup, recovery, id) = a_backup().await;
    let phone = Phone::new();
    let controller = phone.launch().await;
    let mark = phone.directory.path().join(format!("local/{id}.starting"));
    // Neither a file nor empty, so it can be neither made nor removed.
    std::fs::create_dir_all(mark.join("in the way")).expect("directory");
    let restored = controller.restore_backup(&backup, Some(&recovery)).await;
    assert!(
        matches!(restored, Err(LocalError::Storage(_))),
        "{restored:?}"
    );
    assert!(phone.local_keys.is_empty(), "a key was made");
    std::fs::remove_dir_all(&mark).expect("cleared");
    controller
        .restore_backup(&backup, Some(&recovery))
        .await
        .expect("restored");

    std::fs::create_dir_all(mark.join("in the way")).expect("directory");
    for _ in 0..2 {
        let next = phone.launch().await;
        let opened = next.open_local(id).await;
        assert!(matches!(opened, Err(LocalError::Storage(_))), "{opened:?}");
        phone.shut_down().await;
    }
    std::fs::remove_dir_all(&mark).expect("cleared");
    let next = phone.launch().await;
    assert_eq!(notes(&next, id).await, 1);
    phone.shut_down().await;
}

/// A restore an earlier version of the app was ended in left no mark. With
/// only a key, or a file without one, there is nothing to lose.
#[tokio::test]
async fn a_key_or_a_file_left_alone_does_not_stop_a_restore() {
    let (_exports, backup, recovery, id) = a_backup().await;
    for (key, file) in [(true, None), (true, Some(&b""[..])), (false, Some(b"x"))] {
        let phone = Phone::new();
        let controller = phone.launch().await;
        if key {
            phone.local_keys.create(id).await.expect("key");
        }
        if let Some(bytes) = file {
            let local = phone.directory.path().join("local");
            std::fs::create_dir_all(&local).expect("directory");
            std::fs::write(local.join(format!("{id}.sqlite")), bytes).expect("file");
        }
        controller
            .restore_backup(&backup, Some(&recovery))
            .await
            .unwrap_or_else(|error| panic!("{key} {file:?}: {error}"));
        assert_eq!(notes(&controller, id).await, 1);
        phone.shut_down().await;
    }
}

/// The phone may end the app while a sign-out or a wipe deletes the
/// replica. The next launch finishes it, and never opens an empty one.
#[tokio::test]
async fn a_sign_out_the_phone_ended_is_finished_at_the_next_launch() {
    for step in [
        "before the key goes",
        "before the session goes",
        "after the session went",
    ] {
        let phone = Phone::new();
        let workspace = Uuid::now_v7();
        phone.vault.save(&stored(workspace)).await.expect("session");
        phone
            .ended_at(step, async |controller| controller.sign_out().await)
            .await;
        for launch in 0..2 {
            let next = phone.launch().await;
            assert_eq!(next.status().await.phase, Phase::SignedOut, "{step}");
            assert!(phone.vault.load().await.expect("vault").is_none(), "{step}");
            let left = phone.files_in(phone.directory.path(), workspace);
            assert!(left.is_empty(), "{step}: {left:?}");
            assert!(phone.keys.none(), "{step}: a key is left");
            let told = launch == 0 && step != "after the session went";
            assert_eq!(next.status().await.notice.is_some(), told, "{step}");
            phone.shut_down().await;
        }
    }
}

/// A server that takes connections and never answers, as on a bad network.
async fn silent_server() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        let mut taken = Vec::new();
        while let Ok(connection) = listener.accept().await {
            taken.push(connection);
        }
    });
    format!("http://{address}")
}

/// A server that signs devices in to `workspace`, or refuses them and has
/// their copy wiped; and how many devices it signed out.
async fn server(workspace: Uuid, wipes: bool) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("port");
    let address = listener.local_addr().expect("address");
    (
        format!("http://{address}"),
        serve(listener, workspace, wipes),
    )
}

/// [`server`] on a port that is already open.
fn serve(
    listener: tokio::net::TcpListener,
    workspace: Uuid,
    wipes: bool,
) -> Arc<std::sync::atomic::AtomicUsize> {
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    let device = Uuid::now_v7();
    let signed_out = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = signed_out.clone();
    let profile = serde_json::to_value(&stored(workspace).profile).expect("profile");
    let app = axum::Router::new()
        .route(
            "/oauth/token",
            post(move || async move {
                if wipes {
                    let refusal = json!({"error": "invalid_grant", "wipe": true});
                    return (StatusCode::BAD_REQUEST, axum::Json(refusal));
                }
                let tokens = json!({
                    "access_token": "access", "refresh_token": "new", "token_type": "Bearer",
                    "expires_in": 900, "workspace_id": workspace, "device_id": device,
                    "offline_limit_seconds": 3_600,
                });
                (StatusCode::OK, axum::Json(tokens))
            }),
        )
        .route(
            "/api/v1/workspaces/:workspace/devices/current",
            get(move || async move {
                axum::Json(json!({
                    "device": {"id": device},
                    "member": profile["member"],
                    "workspace": profile["workspace"],
                }))
            })
            .delete(move || async move {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                StatusCode::NO_CONTENT
            }),
        );
    tokio::spawn(async move { axum::serve(listener, app).await });
    signed_out
}

impl Phone {
    /// A phone signed in to a new workspace on `server`.
    async fn signed_in(server: String) -> (Self, Uuid) {
        let phone = Self::new();
        let workspace = Uuid::now_v7();
        let session = StoredSession {
            server,
            ..stored(workspace)
        };
        phone.vault.save(&session).await.expect("session");
        (phone, workspace)
    }

    fn wiping_mark(&self, workspace: Uuid) -> PathBuf {
        let marks = self.directory.path().join("wiping");
        marks.join(format!("{workspace}.wiping"))
    }

    /// The next launch opens nothing and leaves nothing; what it said.
    async fn assert_signed_out(&self, workspace: Uuid) -> Option<String> {
        let next = self.launch().await;
        let status = next.status().await;
        assert_eq!(status.phase, Phase::SignedOut);
        assert!(self.vault.load().await.expect("vault").is_none());
        let left = self.files_in(self.directory.path(), workspace);
        assert!(left.is_empty(), "{left:?}");
        assert!(self.keys.none(), "a key is left");
        self.shut_down().await;
        status.notice
    }
}

/// Signing out waits for a server that does not answer, and the member
/// closes the app meanwhile.
#[tokio::test]
async fn a_sign_out_ended_while_it_waits_for_the_server_is_finished() {
    // Also where the mark cannot be made.
    for blocked in [false, true] {
        let (phone, workspace) = Phone::signed_in(silent_server().await).await;
        let controller = phone.launch().await;
        assert_eq!(controller.status().await.phase, Phase::Ready);
        let mark = phone.wiping_mark(workspace);
        if blocked {
            std::fs::create_dir_all(mark.join("in the way")).expect("directory");
        }
        let second = std::time::Duration::from_secs(1);
        let ended = tokio::time::timeout(second, controller.sign_out()).await;
        assert!(ended.is_err(), "it did not wait for the server");
        phone.shut_down().await;
        let session = phone.vault.load().await.expect("vault");
        assert_eq!(session.is_none(), blocked, "the session goes unmarked");
        let notice = phone.assert_signed_out(workspace).await;
        if !blocked {
            let notice = notice.expect("a notice");
            assert!(notice.contains("copy of the workspace was deleted"));
            assert!(notice.contains("revoke the device in Settings"), "{notice}");
            assert!(!mark.exists());
        }
        assert_eq!(phone.assert_signed_out(workspace).await, None);
    }
}

/// Without a mark the session goes before the files do, so whatever moment
/// the app is ended at, the next launch does not open an empty workspace.
#[tokio::test]
async fn a_wipe_that_cannot_be_marked_deletes_the_session_first() {
    let (phone, workspace) = Phone::signed_in("http://127.0.0.1:1".into()).await;
    let mark = phone.wiping_mark(workspace);
    let blocked = mark.clone();
    phone
        .ended_at("before the key goes", async move |controller| {
            std::fs::create_dir_all(blocked.join("in the way")).expect("directory");
            controller.sign_out().await;
        })
        .await;
    assert!(phone.vault.load().await.expect("vault").is_none());
    std::fs::remove_dir_all(&mark).expect("cleared");
    let next = phone.launch().await;
    assert_eq!(next.status().await.phase, Phase::SignedOut);
    phone.shut_down().await;
}

#[tokio::test]
async fn a_wipe_the_server_ordered_is_finished_after_the_phone_ended_it() {
    for step in ["before the key goes", "before the session goes"] {
        let (address, _) = server(Uuid::now_v7(), true).await;
        let (phone, workspace) = Phone::signed_in(address).await;
        // The sync loop's first request meets the refusal, and wipes.
        *phone.stop.step.lock().expect("step") = Some(step);
        let _controller = phone.launch().await;
        let limit = std::time::Duration::from_secs(20);
        tokio::time::timeout(limit, phone.stop.reached.notified())
            .await
            .expect("wiped");
        phone.shut_down().await;
        assert!(phone.assert_signed_out(workspace).await.is_some(), "{step}");
        assert!(!phone.wiping_mark(workspace).exists());
    }
}

/// A file that cannot be deleted is not said to be, and every launch tries
/// again.
#[tokio::test]
async fn a_copy_that_could_not_be_deleted_is_not_said_to_be() {
    let (phone, workspace) = Phone::signed_in("http://127.0.0.1:1".into()).await;
    phone
        .ended_at("before the session goes", async |controller| {
            controller.sign_out().await;
        })
        .await;
    let file = phone.directory.path().join(format!("{workspace}.sqlite"));
    std::fs::create_dir_all(file.join("in the way")).expect("directory");
    let next = phone.launch().await;
    let status = next.status().await;
    assert_eq!(status.phase, Phase::SignedOut);
    let notice = status.notice.expect("a notice");
    assert!(notice.contains("could not be deleted"), "{notice}");
    assert!(!notice.contains("was deleted"), "{notice}");
    assert!(phone.vault.load().await.expect("vault").is_none());
    phone.shut_down().await;
    assert!(phone.wiping_mark(workspace).exists(), "nothing tries again");
    std::fs::remove_dir_all(&file).expect("cleared");
    phone.assert_signed_out(workspace).await;
    assert!(!phone.wiping_mark(workspace).exists());
}

/// The app that signs out, or is wiped, says itself whether the copy went.
#[tokio::test]
async fn a_sign_out_and_a_wipe_say_whether_the_copy_was_deleted() {
    for (ordered, blocked) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("ordered {ordered}, blocked {blocked}");
        // Open, but answering nobody until the test serves it.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let address = format!("http://{}", listener.local_addr().expect("address"));
        let server = if ordered {
            address
        } else {
            "http://127.0.0.1:1".into()
        };
        let (phone, workspace) = Phone::signed_in(server).await;
        let controller = phone.launch().await;
        assert_eq!(controller.status().await.phase, Phase::Ready, "{case}");
        let file = phone.directory.path().join(format!("{workspace}.sqlite"));
        if blocked {
            // Neither a file nor empty, so nothing deletes it.
            std::fs::remove_file(&file).expect("file");
            std::fs::create_dir_all(file.join("in the way")).expect("directory");
        }
        if ordered {
            serve(listener, workspace, true);
        } else {
            controller.sign_out().await;
        }
        let ended = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let status = controller.status().await;
                if status.phase == Phase::SignedOut {
                    break status.notice;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        });
        let notice = ended.await.expect("signed out").expect("a notice");
        let kept = notice.contains("could not be deleted");
        let deleted = notice.contains("was deleted");
        assert_eq!((kept, deleted), (blocked, !blocked), "{case}: {notice}");
        assert_eq!(phone.wiping_mark(workspace).exists(), blocked, "{case}");
        phone.shut_down().await;
    }
}

/// Marks that cannot be read do not lock the member out, and a sign-out
/// then still leaves nothing to open.
#[tokio::test]
async fn marks_that_cannot_be_read_do_not_lock_the_member_out() {
    let (phone, workspace) = Phone::signed_in("http://127.0.0.1:1".into()).await;
    let marks = phone.directory.path().join("wiping");
    std::fs::write(&marks, "not a directory").expect("in the way");
    let controller = phone.launch().await;
    assert_eq!(controller.status().await.phase, Phase::Ready);
    controller.sign_out().await;
    phone.shut_down().await;
    phone.assert_signed_out(workspace).await;
}

#[tokio::test]
async fn an_unfinished_wipe_of_another_workspace_leaves_the_member_signed_in() {
    let (phone, workspace) = Phone::signed_in("http://127.0.0.1:1".into()).await;
    let other = Uuid::now_v7();
    let mark = phone.wiping_mark(other);
    std::fs::create_dir_all(mark.parent().expect("directory")).expect("directory");
    std::fs::write(&mark, "").expect("mark");
    let file = phone.directory.path().join(format!("{other}.sqlite"));
    std::fs::write(&file, "left").expect("file");
    let controller = phone.launch().await;
    let status = controller.status().await;
    assert_eq!((status.phase, status.notice), (Phase::Ready, None));
    let session = phone.vault.load().await.expect("vault").expect("session");
    assert_eq!(session.profile.workspace.id, workspace);
    assert!(!file.exists() && !mark.exists());
    phone.shut_down().await;
}

/// A wipe that could not finish leaves its mark, and the member signs in to
/// the same workspace again: the mark is not the new sign-in's.
#[tokio::test]
async fn an_old_mark_does_not_end_a_new_sign_in() {
    use std::sync::atomic::Ordering::SeqCst;
    let workspace = Uuid::now_v7();
    let (address, signed_out) = server(workspace, false).await;
    let phone = Phone::new();
    phone.signs_in.on.store(true, SeqCst);
    let mark = phone.wiping_mark(workspace);
    let sign_in = format!("{address}/workspaces/{workspace}");

    // One that cannot be removed: the sign-in is refused and not kept.
    let controller = phone.launch().await;
    std::fs::create_dir_all(mark.join("in the way")).expect("directory");
    controller.start_sign_in(&sign_in).expect("started");
    let limit = std::time::Duration::from_secs(20);
    let refused = tokio::time::timeout(limit, async {
        loop {
            let status = controller.status().await;
            if status.phase == Phase::SignedOut {
                break status.notice;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    let notice = refused.await.expect("refused").expect("a notice");
    assert!(notice.contains("storage is unavailable"), "{notice}");
    assert!(phone.vault.load().await.expect("vault").is_none());
    assert_eq!(signed_out.load(SeqCst), 1, "the server keeps the device");

    // One that can: ended as soon as the session is kept, the app opens it.
    std::fs::remove_dir_all(&mark).expect("cleared");
    std::fs::write(&mark, "").expect("mark");
    *phone.stop.step.lock().expect("step") = Some("after the session was saved");
    controller.start_sign_in(&sign_in).expect("started");
    tokio::time::timeout(limit, phone.stop.reached.notified())
        .await
        .expect("signed in");
    phone.shut_down().await;
    let next = phone.launch().await;
    let status = next.status().await;
    assert_eq!((status.phase, status.notice), (Phase::Ready, None));
    assert!(phone.vault.load().await.expect("vault").is_some());
    phone.shut_down().await;
}
