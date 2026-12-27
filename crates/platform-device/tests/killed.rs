//! A restore in a process that is killed, as the phone ends an app: nothing
//! is dropped, closed or flushed. The test runs itself again as the app.

use async_trait::async_trait;
use platform_device::app::{
    AppSettings, Browser, Controller, LocalKeyStore, LocalWorkspace, LocalWorkspaces,
    LoopbackRedirects, MemoryVault, Services, VaultError,
};
use platform_device::backup::MemoryBackupKeys;
use platform_device::{DatabaseKey, KeyError, MemoryKeys};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// The directory of the phone the killed process is the app of.
const PHONE: &str = "LIMIARA_TEST_KILLED_PHONE";
const TEST: &str = "a_restore_killed_at_any_moment_can_be_made_again";

/// The keychain, which outlives the process: each entry a file, replaced
/// whole.
struct Keychain(PathBuf);

impl Keychain {
    fn write(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        let new = self.0.join(format!("{name}.new"));
        std::fs::write(&new, bytes)?;
        std::fs::rename(new, self.0.join(name))
    }

    fn read(&self, name: &str) -> std::io::Result<Option<Vec<u8>>> {
        match std::fs::read(self.0.join(name)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[async_trait]
impl LocalKeyStore for Keychain {
    async fn create(&self, workspace: Uuid) -> Result<(), KeyError> {
        if self.existing(workspace).await?.is_some() {
            return Err(KeyError::Unavailable);
        }
        self.write(&workspace.to_string(), DatabaseKey::generate().as_bytes())
            .map_err(|_| KeyError::Unavailable)
    }

    async fn existing(&self, workspace: Uuid) -> Result<Option<DatabaseKey>, KeyError> {
        let found = self.read(&workspace.to_string());
        let found = found.map_err(|_| KeyError::Unavailable)?;
        found
            .map(|bytes| <[u8; 32]>::try_from(bytes).map(DatabaseKey::from_bytes))
            .transpose()
            .map_err(|_| KeyError::Unavailable)
    }

    async fn destroy(&self, workspace: Uuid) -> Result<(), KeyError> {
        let _ = std::fs::remove_file(self.0.join(workspace.to_string()));
        Ok(())
    }
}

#[async_trait]
impl LocalWorkspaces for Keychain {
    async fn load(&self) -> Result<Vec<LocalWorkspace>, VaultError> {
        let list = self.read("list").map_err(|e| VaultError(e.to_string()))?;
        list.map_or(Ok(Vec::new()), |list| {
            serde_json::from_slice(&list).map_err(|e| VaultError(e.to_string()))
        })
    }

    async fn save(&self, workspaces: &[LocalWorkspace]) -> Result<(), VaultError> {
        let list = serde_json::to_vec(workspaces).map_err(|e| VaultError(e.to_string()))?;
        self.write("list", &list)
            .map_err(|e| VaultError(e.to_string()))
    }
}

struct NoBrowser;

impl Browser for NoBrowser {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser in tests".into())
    }
}

async fn launch(phone: &Path) -> Arc<Controller> {
    let keychain = phone.join("keychain");
    std::fs::create_dir_all(&keychain).expect("keychain");
    let controller = Controller::new(
        phone.join("workspaces"),
        AppSettings {
            redirect_uri: "http://127.0.0.1:47185/callback".into(),
            device_name: "Test".into(),
            platform: "ios".into(),
        },
        Services {
            vault: Arc::new(MemoryVault::default()),
            keys: Arc::new(MemoryKeys::new()),
            local_workspaces: Arc::new(Keychain(keychain.clone())),
            local_keys: Arc::new(Keychain(keychain)),
            backup_keys: Arc::new(MemoryBackupKeys::default()),
            backup_folders: Arc::new(platform_device::auto_backup::NoBackupFolders),
            browser: Arc::new(NoBrowser),
            redirects: Arc::new(
                LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
            ),
        },
    );
    controller.resume().await;
    controller
}

/// When the process is killed: once a file of the workspace is there, or
/// after a part of the time a whole restore takes.
#[derive(Debug, Clone, Copy)]
enum Moment {
    Once(&'static str),
    After(u32),
}

/// The app restores the backup beside `phone` and is killed at `moment`, if
/// it has not finished by then; without a moment it must finish. Answers how
/// long it ran from the start of the restore.
fn restore_killed(phone: &Path, id: Uuid, moment: Option<Moment>, whole: Duration) -> Duration {
    use std::io::BufRead as _;
    let mut app = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", TEST, "--nocapture"])
        .env(PHONE, phone)
        .stdout(Stdio::piped())
        .spawn()
        .expect("the app");
    let mut said = std::io::BufReader::new(app.stdout.take().expect("output")).lines();
    said.by_ref()
        .map(|line| line.expect("a line"))
        .find(|line| line.contains("restoring"))
        .expect("the restore starts");
    let started = Instant::now();
    match moment {
        None => {
            assert!(app.wait().expect("ended").success());
            return started.elapsed();
        }
        Some(Moment::Once(suffix)) => {
            let file = phone.join(format!("workspaces/local/{id}{suffix}"));
            while std::fs::symlink_metadata(&file).is_err()
                && app.try_wait().expect("asked").is_none()
            {
                std::thread::yield_now();
            }
        }
        Some(Moment::After(part)) => std::thread::sleep(whole * part / 16),
    }
    // SIGKILL, where there are signals.
    app.kill().expect("killed");
    app.wait().expect("ended");
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_killed_at_any_moment_can_be_made_again() {
    if let Ok(phone) = std::env::var(PHONE) {
        let phone = PathBuf::from(phone);
        let recovery = std::fs::read_to_string(phone.join("recovery")).expect("recovery key");
        let app = launch(&phone).await;
        println!("restoring");
        app.restore_backup(&phone.join("backup"), Some(&recovery))
            .await
            .expect("restored");
        app.shut_down().await;
        return;
    }
    let first = tempfile::tempdir().expect("dir");
    let app = launch(first.path()).await;
    let made = app.create_local("Notebook", "Ada").await.expect("create");
    let backup = app
        .export_backup(&first.path().join("exports"))
        .await
        .expect("backup");
    app.shut_down().await;
    let recovery = backup.recovery_key.expect("recovery key");
    let new_phone = || {
        let phone = tempfile::tempdir().expect("dir");
        std::fs::copy(&backup.path, phone.path().join("backup")).expect("backup");
        std::fs::write(phone.path().join("recovery"), &recovery).expect("recovery key");
        phone
    };
    let whole = restore_killed(new_phone().path(), made.id, None, Duration::ZERO);

    let files = [".starting", ".sqlite", ".sqlite-journal", ".sqlite-wal"].map(Moment::Once);
    let (mut unfinished, mut half_written) = (0, 0);
    for moment in files.into_iter().chain((0..16).map(Moment::After)) {
        // As this version leaves it, and as one without marks did.
        for marks in [true, false] {
            let phone = new_phone();
            restore_killed(phone.path(), made.id, Some(moment), whole);
            let local = phone.path().join("workspaces/local");
            let left = |suffix: &str| local.join(format!("{}{suffix}", made.id));
            if !marks {
                let _ = std::fs::remove_file(left(".starting"));
            }
            half_written += u32::from(left(".sqlite-journal").exists());
            let app = launch(phone.path()).await;
            let mut listed = app.local_workspaces().await.expect("list");
            if listed.is_empty() {
                unfinished += 1;
                let restored = app
                    .restore_backup(&phone.path().join("backup"), Some(&recovery))
                    .await;
                match restored {
                    Ok(_) => {}
                    // Whole, but for its place in the list.
                    Err(platform_device::app::LocalError::Found) if !marks => {}
                    Err(error) => panic!("{moment:?}, marks {marks}: {error}"),
                }
                listed = app.local_workspaces().await.expect("list");
            }
            assert_eq!(listed.len(), 1, "{moment:?}, marks {marks}");
            app.open_local(made.id)
                .await
                .unwrap_or_else(|error| panic!("{moment:?}, marks {marks}: {error}"));
            app.shut_down().await;
        }
    }
    assert!(unfinished > 0, "every restore had finished");
    assert!(half_written > 0, "none was killed while it wrote the file");
}
