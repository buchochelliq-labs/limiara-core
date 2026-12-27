//! The desktop's keychain for the app's secrets (ADR 0024, "Encryption at
//! rest"; ADR 0029): the signed-in session, with its rotating refresh
//! token, and each workspace file's database key. Nothing secret is written
//! to the app's directory.
//!
//! - macOS and iOS: the Keychain.
//! - Windows: the Credential Manager.
//! - Linux: the kernel's keyring (keyutils), which keeps the secrets until
//!   the member logs out, or where there is no login session, until they go
//!   unused for as long as the kernel is set to keep them (three days). The next launch after that finds no session and
//!   signs in again, starting a fresh replica. A Secret Service store that
//!   survives logging out is a follow-up (docs/roadmap).
//!
//! - Android: the Keystore, through the `device-keystore` plugin: an
//!   AES-256-GCM key held by the Android Keystore encrypts each secret, and
//!   only the ciphertext is written to the app's private preferences.

use async_trait::async_trait;
use platform_device::app::{
    LocalKeyStore, LocalWorkspace, LocalWorkspaces, SessionVault, StoredSession, VaultError,
};
use platform_device::backup::{BackupKey, BackupKeyStore, SharedBackupKeys, StoredBackupKey};
use platform_device::{DatabaseKey, DatabaseKeys, KeyError};
use std::sync::Arc;
use uuid::Uuid;

/// The keychain service every entry is filed under.
pub const SERVICE: &str = "app.limiara.shell";
const SESSION: &str = "session";
/// The list of local workspaces (ADR 0024, "Standalone workspaces"): an
/// entry of its own, which sign-out and a wipe never touch.
const LOCAL_WORKSPACES: &str = "local-workspaces";

fn key_entry(tenant_id: Uuid) -> String {
    format!("workspace-key-{tenant_id}")
}

/// A local workspace's key is filed under a name of its own, so a synced
/// replica's key and a local workspace's never share an entry, even for
/// the same id.
fn local_key_entry(tenant_id: Uuid) -> String {
    format!("local-workspace-key-{tenant_id}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0_u8; 32];
    if text.len() != 64 {
        return None;
    }
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}

/// Held while an entry that is made only once is looked for and made, or
/// destroyed: the platforms have no call that makes an entry only where
/// there is none. One for each entry, for the whole process. The work itself
/// holds it, so a caller that goes away does not let go of it half way.
fn turn_of(service: &str, user: &str) -> Arc<tokio::sync::Mutex<()>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, PoisonError};
    type Turns = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;
    static TURNS: OnceLock<Turns> = OnceLock::new();
    TURNS
        .get_or_init(Turns::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(format!("{service}/{user}"))
        .or_default()
        .clone()
}

/// How long destroying an entry waits for its turn. A wipe must go on while
/// the keychain is stuck; whoever is given a key after it destroys that key.
const TURN_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The platform keychain under one service name.
#[derive(Debug, Clone)]
pub struct Keychain {
    service: String,
    /// The Keystore plugin's store; [`Keychain::with_store`] sets it.
    #[cfg(target_os = "android")]
    store: Option<device_keystore::Store<tauri::Wry>>,
}

impl Default for Keychain {
    fn default() -> Self {
        Self::new(SERVICE)
    }
}

impl Keychain {
    /// `service` separates apps, and tests from the app.
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            #[cfg(target_os = "android")]
            store: None,
        }
    }

    /// Android: the Keystore plugin's store to keep the secrets in.
    #[cfg(target_os = "android")]
    pub fn with_store(mut self, store: device_keystore::Store<tauri::Wry>) -> Self {
        self.store = Some(store);
        self
    }
}

/// Runs `work` where it may block.
#[cfg(not(any(target_os = "android", target_os = "linux")))]
async fn off_runtime<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())
}

/// Runs `work` where it may block, in turn, on the one thread that talks to
/// the kernel's keyring. A session keyring belongs to a thread: where the
/// process was started without one, each thread is given its own, with its
/// own copies, and one thread goes on finding a secret that another has
/// replaced or destroyed.
#[cfg(target_os = "linux")]
async fn off_runtime<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    use std::sync::{mpsc, OnceLock};
    type Work = Box<dyn FnOnce() + Send>;
    static KEYRING: OnceLock<Option<mpsc::Sender<Work>>> = OnceLock::new();

    let unavailable = || "the keyring's thread is not running".to_owned();
    let thread = KEYRING.get_or_init(|| {
        let (sender, waiting) = mpsc::channel::<Work>();
        std::thread::Builder::new()
            .name("keyring".into())
            .spawn(move || {
                // The first entry is what gives the thread its session
                // keyring, linked to the one that outlives the process, and
                // looks in another itself. Without this one, which holds
                // nothing, the first secret asked for after a restart is
                // not found, and a new key is made in its place.
                drop(keyring::Entry::new(SERVICE, "first"));
                for work in waiting {
                    // A panic fails its own call, whose answer is dropped,
                    // and not every call after it.
                    drop(std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)));
                }
            })
            .ok()
            .map(|_| sender)
    });
    let (answer, answered) = tokio::sync::oneshot::channel();
    thread
        .as_ref()
        .ok_or_else(unavailable)?
        .send(Box::new(move || drop(answer.send(work()))))
        .map_err(|_| unavailable())?;
    answered.await.map_err(|_| unavailable())
}

#[cfg(not(target_os = "android"))]
impl Keychain {
    /// Runs a keychain call off the async runtime: the platform APIs block.
    async fn call<T: Send + 'static>(
        &self,
        user: String,
        work: impl FnOnce(keyring::Entry) -> keyring::Result<T> + Send + 'static,
    ) -> Result<Option<T>, String> {
        let service = self.service.clone();
        let outcome =
            off_runtime(move || keyring::Entry::new(&service, &user).and_then(work)).await?;
        match outcome {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn read(&self, user: String) -> Result<Option<String>, String> {
        self.call(user, |entry| entry.get_password()).await
    }

    async fn write(&self, user: String, secret: String) -> Result<(), String> {
        self.call(user, move |entry| entry.set_password(&secret))
            .await
            .map(|_| ())
    }

    async fn delete(&self, user: String) -> Result<(), String> {
        let turn = turn_of(&self.service, &user).lock_owned();
        let turn = tokio::time::timeout(TURN_WAIT, turn).await;
        self.call(user, move |entry| {
            let _turn = turn;
            entry.delete_credential()
        })
        .await
        .map(|_| ())
    }

    /// The secret filed under `user`, or `fresh`, stored there now, if there
    /// was none; and whether it was.
    async fn read_or_make(&self, user: String, fresh: String) -> Result<(String, bool), String> {
        let turn = turn_of(&self.service, &user).lock_owned().await;
        self.call(user, move |entry| {
            let _turn = turn;
            match entry.get_password() {
                Ok(secret) => Ok((secret, false)),
                Err(keyring::Error::NoEntry) => entry.set_password(&fresh).map(|()| (fresh, true)),
                Err(error) => Err(error),
            }
        })
        .await?
        .ok_or_else(|| "the keychain did not keep the entry".to_owned())
    }
}

/// Android: entries are named `<service>/<user>` in the Keystore plugin's
/// store.
#[cfg(target_os = "android")]
impl Keychain {
    async fn call<T: Send + 'static>(
        &self,
        user: String,
        work: impl FnOnce(
                device_keystore::Store<tauri::Wry>,
                String,
            ) -> Result<T, device_keystore::StoreError>
            + Send
            + 'static,
    ) -> Result<T, String> {
        let store = self
            .store
            .clone()
            .ok_or_else(|| "the Android Keystore is not available".to_owned())?;
        let name = format!("{}/{user}", self.service);
        tokio::task::spawn_blocking(move || work(store, name))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())
    }

    async fn read(&self, user: String) -> Result<Option<String>, String> {
        self.call(user, |store, name| store.get(&name)).await
    }

    async fn write(&self, user: String, secret: String) -> Result<(), String> {
        self.call(user, move |store, name| store.set(&name, &secret))
            .await
    }

    async fn delete(&self, user: String) -> Result<(), String> {
        let turn = turn_of(&self.service, &user).lock_owned();
        let turn = tokio::time::timeout(TURN_WAIT, turn).await;
        self.call(user, move |store, name| {
            let _turn = turn;
            store.delete(&name)
        })
        .await
    }

    /// The secret filed under `user`, or `fresh`, stored there now, if there
    /// was none; and whether it was.
    async fn read_or_make(&self, user: String, fresh: String) -> Result<(String, bool), String> {
        let turn = turn_of(&self.service, &user).lock_owned().await;
        self.call(user, move |store, name| {
            let _turn = turn;
            match store.get(&name)? {
                Some(secret) => Ok((secret, false)),
                None => store.set(&name, &fresh).map(|()| (fresh, true)),
            }
        })
        .await
    }

    /// Writes [`PROBE_VALUE`] under `probe`, reads it back and checks it.
    /// The entry stays, so a test can look for it, as ciphertext, in the
    /// app's files.
    pub async fn probe(&self) -> Result<(), String> {
        self.write(PROBE.into(), PROBE_VALUE.into()).await?;
        match self.read(PROBE.into()).await? {
            Some(value) if value == PROBE_VALUE => Ok(()),
            _ => Err("the Android Keystore did not return what was stored".into()),
        }
    }
}

/// The entry and plaintext of the debug build's Keystore check.
#[cfg(target_os = "android")]
const PROBE: &str = "probe";
#[cfg(target_os = "android")]
const PROBE_VALUE: &str = "keystore-probe-plaintext";

#[async_trait]
impl SessionVault for Keychain {
    async fn load(&self) -> Result<Option<StoredSession>, VaultError> {
        let Some(text) = self.read(SESSION.into()).await.map_err(VaultError)? else {
            return Ok(None);
        };
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|_| VaultError("the stored session is unreadable".into()))
    }

    async fn save(&self, session: &StoredSession) -> Result<(), VaultError> {
        let text = serde_json::to_string(session).map_err(|error| VaultError(error.to_string()))?;
        self.write(SESSION.into(), text).await.map_err(VaultError)
    }

    async fn delete(&self) -> Result<(), VaultError> {
        Keychain::delete(self, SESSION.into())
            .await
            .map_err(VaultError)
    }
}

#[async_trait]
impl LocalWorkspaces for Keychain {
    async fn load(&self) -> Result<Vec<LocalWorkspace>, VaultError> {
        let Some(text) = self
            .read(LOCAL_WORKSPACES.into())
            .await
            .map_err(VaultError)?
        else {
            return Ok(Vec::new());
        };
        serde_json::from_str(&text)
            .map_err(|_| VaultError("the list of local workspaces is unreadable".into()))
    }

    async fn save(&self, workspaces: &[LocalWorkspace]) -> Result<(), VaultError> {
        let text =
            serde_json::to_string(workspaces).map_err(|error| VaultError(error.to_string()))?;
        self.write(LOCAL_WORKSPACES.into(), text)
            .await
            .map_err(VaultError)
    }
}

/// Local workspaces' database keys, in the same keychain under their own
/// names ([`local_key_entry`]). A key is made only when its workspace is
/// created, never when it is opened.
#[derive(Debug, Clone)]
pub struct LocalKeys(pub Keychain);

#[async_trait]
impl LocalKeyStore for LocalKeys {
    async fn create(&self, workspace: Uuid) -> Result<(), KeyError> {
        let fresh = hex(DatabaseKey::generate().as_bytes());
        match self.0.read_or_make(local_key_entry(workspace), fresh).await {
            Ok((_, true)) => Ok(()),
            _ => Err(KeyError::Unavailable),
        }
    }

    async fn existing(&self, workspace: Uuid) -> Result<Option<DatabaseKey>, KeyError> {
        match self
            .0
            .read(local_key_entry(workspace))
            .await
            .map_err(|_| KeyError::Unavailable)?
        {
            Some(text) => unhex(&text)
                .map(|bytes| Some(DatabaseKey::from_bytes(bytes)))
                .ok_or(KeyError::Unavailable),
            None => Ok(None),
        }
    }

    async fn destroy(&self, workspace: Uuid) -> Result<(), KeyError> {
        Keychain::delete(&self.0, local_key_entry(workspace))
            .await
            .map_err(|_| KeyError::Unavailable)
    }
}

/// A local workspace's backup key, under a name of its own
/// ([`backup_entry`]), and again under its key id ([`backup_id_entry`]) so
/// a backup restores without its recovery key (ADR 0024, "Export to Files
/// and backup to a folder"); and, where the device has one, the store the
/// member's other devices share.
#[derive(Clone)]
pub struct BackupKeys(pub Keychain, pub Option<Arc<dyn SharedBackupKeys>>);

impl std::fmt::Debug for BackupKeys {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BackupKeys")
            .field("keychain", &self.0)
            .field("shared", &self.1.is_some())
            .finish()
    }
}

fn backup_entry(workspace: Uuid) -> String {
    format!("local-backup-key-{workspace}")
}

/// `None` for an id that is not 16 hexadecimal digits, so no text from a
/// file name reaches an entry's name.
fn backup_id_entry(key_id: &str) -> Option<String> {
    platform_device::backup::valid_key_id(key_id).then(|| format!("local-backup-key-id-{key_id}"))
}

impl BackupKeys {
    async fn stored(&self, workspace: Uuid) -> Result<Option<StoredBackupKey>, KeyError> {
        let Some(text) = self
            .0
            .read(backup_entry(workspace))
            .await
            .map_err(|_| KeyError::Unavailable)?
        else {
            return Ok(None);
        };
        let mut parts = text.split(':');
        let (Some(id), Some(set_id), Some(key), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(KeyError::Unavailable);
        };
        backup_id_entry(id).ok_or(KeyError::Unavailable)?;
        if !platform_device::backup::valid_set_id(set_id) {
            return Err(KeyError::Unavailable);
        }
        let key = unhex(key).ok_or(KeyError::Unavailable)?;
        Ok(Some(StoredBackupKey {
            key: BackupKey {
                id: id.to_owned(),
                key: DatabaseKey::from_bytes(key),
            },
            set_id: set_id.to_owned(),
        }))
    }
}

#[async_trait]
impl BackupKeyStore for BackupKeys {
    async fn get(&self, workspace: Uuid) -> Result<Option<StoredBackupKey>, KeyError> {
        self.stored(workspace).await
    }

    async fn put(&self, workspace: Uuid, stored: &StoredBackupKey) -> Result<(), KeyError> {
        let id_entry = backup_id_entry(&stored.key.id).ok_or(KeyError::Unavailable)?;
        if !platform_device::backup::valid_set_id(&stored.set_id) {
            return Err(KeyError::Unavailable);
        }
        let previous = self.stored(workspace).await.ok().flatten();
        let key = hex(stored.key.key.as_bytes());
        self.0
            .write(id_entry, key.clone())
            .await
            .map_err(|_| KeyError::Unavailable)?;
        self.0
            .write(
                backup_entry(workspace),
                format!("{}:{}:{key}", stored.key.id, stored.set_id),
            )
            .await
            .map_err(|_| KeyError::Unavailable)?;
        // A replaced key no longer restores without its recovery key.
        if let Some(previous) = previous.filter(|previous| previous.key.id != stored.key.id) {
            if let Some(entry) = backup_id_entry(&previous.key.id) {
                let _ = Keychain::delete(&self.0, entry).await;
            }
        }
        Ok(())
    }

    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError> {
        let Some(entry) = backup_id_entry(key_id) else {
            return Ok(None);
        };
        match self
            .0
            .read(entry)
            .await
            .map_err(|_| KeyError::Unavailable)?
        {
            Some(text) => unhex(&text)
                .map(|bytes| Some(DatabaseKey::from_bytes(bytes)))
                .ok_or(KeyError::Unavailable),
            None => Ok(None),
        }
    }

    async fn forget(&self, workspace: Uuid) -> Result<(), KeyError> {
        if let Some(stored) = self.stored(workspace).await.ok().flatten() {
            if let Some(entry) = backup_id_entry(&stored.key.id) {
                Keychain::delete(&self.0, entry)
                    .await
                    .map_err(|_| KeyError::Unavailable)?;
            }
        }
        Keychain::delete(&self.0, backup_entry(workspace))
            .await
            .map_err(|_| KeyError::Unavailable)
    }

    fn shared(&self) -> Option<Arc<dyn SharedBackupKeys>> {
        self.1.clone()
    }
}

/// iCloud Keychain (ADR 0024, "Keys"): backup keys kept as keychain items
/// that iCloud Keychain syncs to the member's other Apple devices on the
/// same account. Each holds one backup key, under its id, and nothing
/// else: no workspace's name or id. The items are readable only while the
/// device is unlocked, the default for an item that syncs.
#[cfg(target_os = "ios")]
#[derive(Debug, Clone)]
pub struct ICloudKeychain {
    service: String,
}

#[cfg(target_os = "ios")]
impl Default for ICloudKeychain {
    fn default() -> Self {
        Self {
            service: SERVICE.to_owned(),
        }
    }
}

/// The synced item's account: the key id, checked, so no text from a file
/// name reaches it.
#[cfg(target_os = "ios")]
fn shared_entry(key_id: &str) -> Option<String> {
    platform_device::backup::valid_key_id(key_id).then(|| format!("shared-backup-key-{key_id}"))
}

#[cfg(target_os = "ios")]
impl ICloudKeychain {
    /// Runs `work` off the async runtime, since the Security framework
    /// blocks, with the options for `account`'s item. Only items that sync:
    /// the device's own entries are never read, written or deleted here.
    /// The options are made on the blocking thread, as they cannot move
    /// between threads.
    async fn call<T: Send + 'static>(
        &self,
        account: String,
        work: impl FnOnce(security_framework::passwords::PasswordOptions) -> Result<T, KeyError>
            + Send
            + 'static,
    ) -> Result<T, KeyError> {
        let service = self.service.clone();
        tokio::task::spawn_blocking(move || {
            let mut options = security_framework::passwords::PasswordOptions::new_generic_password(
                &service, &account,
            );
            options.set_access_synchronized(Some(true));
            work(options)
        })
        .await
        .map_err(|_| KeyError::Unavailable)?
    }
}

/// The Security framework's "no such item".
#[cfg(target_os = "ios")]
const ITEM_NOT_FOUND: i32 = -25300;

#[cfg(target_os = "ios")]
#[async_trait]
impl SharedBackupKeys for ICloudKeychain {
    async fn put(&self, key: &BackupKey) -> Result<(), KeyError> {
        let account = shared_entry(&key.id).ok_or(KeyError::Unavailable)?;
        let secret = hex(key.key.as_bytes());
        self.call(account, move |options| {
            security_framework::passwords::set_generic_password_options(secret.as_bytes(), options)
                .map_err(|_| KeyError::Unavailable)
        })
        .await
    }

    async fn find(&self, key_id: &str) -> Result<Option<DatabaseKey>, KeyError> {
        let Some(account) = shared_entry(key_id) else {
            return Ok(None);
        };
        let found = self
            .call(
                account,
                |options| match security_framework::passwords::generic_password(options) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
                    Err(_) => Err(KeyError::Unavailable),
                },
            )
            .await?;
        match found {
            Some(bytes) => std::str::from_utf8(&bytes)
                .ok()
                .and_then(unhex)
                .map(|bytes| Some(DatabaseKey::from_bytes(bytes)))
                .ok_or(KeyError::Unavailable),
            None => Ok(None),
        }
    }

    async fn remove(&self, key_id: &str) -> Result<(), KeyError> {
        let Some(account) = shared_entry(key_id) else {
            return Ok(());
        };
        self.call(account, |options| {
            match security_framework::passwords::delete_generic_password_options(options) {
                Ok(()) => Ok(()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
                Err(_) => Err(KeyError::Unavailable),
            }
        })
        .await
    }
}

impl Keychain {
    /// The key filed under `user`, made and stored the first time.
    async fn key_named(&self, user: String) -> Result<DatabaseKey, KeyError> {
        let fresh = hex(DatabaseKey::generate().as_bytes());
        let (text, _) = self
            .read_or_make(user, fresh)
            .await
            .map_err(|_| KeyError::Unavailable)?;
        unhex(&text)
            .map(DatabaseKey::from_bytes)
            .ok_or(KeyError::Unavailable)
    }
}

#[async_trait]
impl DatabaseKeys for Keychain {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        self.key_named(key_entry(tenant_id)).await
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        Keychain::delete(self, key_entry(tenant_id))
            .await
            .map_err(|_| KeyError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also where the process has a session keyring that its threads share,
    /// so that the tests against the keyring itself cannot tell.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn keyring_calls_share_one_thread_that_outlives_a_panic() {
        let calls: Vec<_> = (0..16)
            .map(|_| {
                tokio::spawn(off_runtime(|| {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    std::thread::current().id()
                }))
            })
            .collect();
        let mut threads = std::collections::HashSet::new();
        for call in calls {
            threads.insert(call.await.expect("joined").expect("answered"));
        }
        assert_eq!(threads.len(), 1);
        let failed = off_runtime(|| -> () { panic!("a failing call") }).await;
        assert!(failed.is_err());
        let after = off_runtime(|| std::thread::current().id()).await;
        assert!(threads.contains(&after.expect("still answering")));
    }

    #[test]
    fn keys_round_trip_as_hex() {
        let key = DatabaseKey::generate();
        assert_eq!(unhex(&hex(key.as_bytes())), Some(*key.as_bytes()));
        assert_eq!(unhex("00"), None);
        assert_eq!(unhex(&"zz".repeat(32)), None);
    }

    #[test]
    fn backup_key_entries_take_only_a_key_id() {
        let workspace = Uuid::now_v7();
        assert_eq!(
            backup_entry(workspace),
            format!("local-backup-key-{workspace}")
        );
        assert_eq!(
            backup_id_entry("0123456789abcdef").as_deref(),
            Some("local-backup-key-id-0123456789abcdef")
        );
        for refused in [
            "",
            "0123",
            "0123456789ABCDEF",
            "0123456789abcdeg",
            "../../session00000",
            "0123456789abcdef0",
        ] {
            assert_eq!(backup_id_entry(refused), None, "{refused}");
        }
    }

    #[test]
    fn local_keys_have_names_of_their_own() {
        let id = Uuid::now_v7();
        assert_ne!(key_entry(id), local_key_entry(id));
        assert!(!local_key_entry(id).starts_with(&key_entry(id)));
        assert_ne!(LOCAL_WORKSPACES, SESSION);
    }
}
