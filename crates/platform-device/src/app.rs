//! The app's sign-in and sync lifecycle (ADR 0029, ADR 0024 §4), the same
//! on every platform. The native shell supplies the parts that differ:
//!
//! - a [`Browser`] that opens the system browser (the desktop's default
//!   browser, `ASWebAuthenticationSession` on iOS, Custom Tabs on Android);
//! - [`Redirects`] that receive the sign-in's redirect: [`LoopbackRedirects`]
//!   on desktop, the app's private-use scheme on phones;
//! - a [`SessionVault`] and [`DatabaseKeys`] in the platform keychain.
//!
//! The [`Controller`] signs the member in through the server's device
//! flow, builds the replica's engine for them from `GET /devices/current`,
//! runs the first sync and then follows the workspace. Sign-out, and a
//! server that refuses the device, delete the replica and its key. There
//! is no password anywhere.
//!
//! It also keeps the device's local workspaces (ADR 0024, "Standalone
//! workspaces"): workspaces with no server, each with a device-local owner.
//! Their files live in their own directory and their keys under their own
//! keychain names ([`Services::local_keys`]), and their list is its own
//! keychain entry ([`LocalWorkspaces`]), so sign-out and a wipe the server
//! orders never reach them. One workspace is open at a time: a local one,
//! a synced one or the demonstration.
//!
//! It also owns the shell's local services (ADR 0034 §9): the replica change
//! feed, which the open workspace's engine, bridge, sync loop and lease
//! report to, and which sign-out and wipe close; and the route context the
//! bridge sets. Native plugins reach them through [`Controller::grant`].

use crate::activity::{ActivityService, ActivitySettings, ActivitySettingsError};
use crate::arrival::{ArrivalService, ArrivalSettings, ArrivalSettingsError};
use crate::assistant::confirm::SystemClock;
use crate::assistant::DeviceAssistantSettings;
use crate::capabilities::{LocalServices, PluginDeclaration, PluginGrant};
use crate::energy_share::{EnergyDays, EnergySharing, EnergySharingError, EnergySharingStatus};
use crate::feed::{ClearReason, FeedTap};
use crate::maps::{MapError, MapService};
use crate::reminders::{ReminderService, ReminderSettings, ReminderSettingsError};
use crate::unfinished::Unfinished;
use crate::{
    device_databases, Bridge, DatabaseKey, DatabaseKeys, DeviceHost, KeyError, Member, Workspace,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{MutationContext, ObjectCaller, ObjectService, ObjectStore};
use platform_storage::sqlite::{SqliteStoreError, SqliteTenantDatabases};
pub use platform_sync::PushProvider;
use platform_sync::{
    AuthError, DeviceSession, HttpTransport, Registration, SignIn, SyncClient, SyncError,
    SyncReport, TokenClient, TokenSink, Tokens,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use url::Url;
use uuid::Uuid;

/// How long the app waits for the member to finish in the browser.
const SIGN_IN_WAIT: Duration = Duration::from_secs(10 * 60);
/// How often a device that shares its battery summaries looks for new
/// ones after a sync: iOS delivers at most one a day.
const ENERGY_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How soon after a failed attempt a sync may try again.
const ENERGY_RETRY: Duration = Duration::from_secs(5 * 60);
/// Retry delays after a sync that could not reach the server.
const RETRY_MIN: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);
/// How often the app rereads the member's profile, so a change to their
/// permissions or roles reaches the replica's engine.
const PROFILE_EVERY: Duration = Duration::from_secs(15 * 60);
/// How often a sync held on mobile data still refreshes the device's
/// token, so a device revoked meanwhile is wiped.
const HELD_CHECK_EVERY: Duration = PROFILE_EVERY;
/// How long sign-out waits for the server before it wipes anyway.
const SIGN_OUT_WAIT: Duration = Duration::from_secs(10);
/// How much of [`SIGN_OUT_WAIT`] asking the server to delete the battery
/// days may take, waiting for a stopped share to let go included, so the
/// sign-out itself is always sent.
const SIGN_OUT_ENERGY_WAIT: Duration = Duration::from_secs(5);
/// The largest redirect request the loopback listener reads.
const REDIRECT_MAX: usize = 8 * 1024;
/// How often the app rereads the offline lease at most, so the change feed
/// reports a replica that locks while the app is open.
const LEASE_EVERY: Duration = Duration::from_secs(60);

/// The member profile the app stores, from `GET /devices/current`.
pub use platform_sync::{DeviceProfile, ProfileMember, ProfileWorkspace};

const WIPED: &str =
    "This device no longer has access to the workspace, so its copy was deleted. Sign in again to continue.";
/// [`WIPED`], when a file could not be deleted.
const NOT_WIPED: &str =
    "This device no longer has access to the workspace, but its copy could not be deleted. Restart the app to try again.";
/// What a sign-out made of the replica.
const COPY_DELETED: &str = "This device's copy of the workspace was deleted";
const COPY_KEPT: &str =
    "This device's copy of the workspace could not be deleted: restart the app to try again";
const DAYS_STAY: &str =
    " The battery days it shared stay with the workspace until then, for at most 90 days.";

// --- Ports -------------------------------------------------------------------

/// What the app keeps between launches, in the platform keychain: the
/// server, the rotating refresh token and the member's profile, so the
/// replica opens offline.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredSession {
    pub server: String,
    pub refresh_token: String,
    pub offline_limit_seconds: u64,
    pub profile: DeviceProfile,
    /// The member's assistant settings on this device (ADR 0034 §4); a
    /// session saved before they existed has the defaults.
    #[serde(default)]
    pub assistant: DeviceAssistantSettings,
    /// Whether the member shares this device's battery summaries with the
    /// workspace, and which days the server has; a session saved before
    /// sharing existed has it off.
    #[serde(default)]
    pub energy: EnergySharing,
    /// The member's arrival prompt on this device (ADR 0041 §13): off
    /// until they turn it on. It goes with the session, so whoever signs
    /// in next starts with it off.
    #[serde(default, skip_serializing_if = "ArrivalSettings::is_default")]
    pub arrival: ArrivalSettings,
    /// The activities in progress the member turned on for this device's
    /// lock screen (ADR 0054 §7): none until they turn one on. It goes
    /// with the session, so whoever signs in next starts with none.
    #[serde(default, skip_serializing_if = "ActivitySettings::is_default")]
    pub activity: ActivitySettings,
    /// The reminders the member turned on for this device (ADR 0054 §7):
    /// none until they turn one on. They go with the session, so whoever
    /// signs in next starts with none.
    #[serde(default, skip_serializing_if = "ReminderSettings::is_default")]
    pub reminders: ReminderSettings,
    /// The member's yes that this phone sends where it is to its maps, for
    /// each way they ask for (ADR 0041 §10): no until they say it. It goes
    /// with the session, so whoever signs in next is asked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ways_from_here: bool,
}

impl fmt::Debug for StoredSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StoredSession")
            .field("server", &self.server)
            .field("offline_limit_seconds", &self.offline_limit_seconds)
            .field("profile", &self.profile)
            .field("assistant", &self.assistant)
            .field("energy_sharing", &self.energy.on)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
#[error("the keychain is unavailable: {0}")]
pub struct VaultError(pub String);

/// The platform keychain's entry for the signed-in session.
#[async_trait]
pub trait SessionVault: Send + Sync {
    async fn load(&self) -> Result<Option<StoredSession>, VaultError>;
    async fn save(&self, session: &StoredSession) -> Result<(), VaultError>;
    async fn delete(&self) -> Result<(), VaultError>;
}

/// A vault in memory, for tests: nothing survives the process.
#[derive(Default)]
pub struct MemoryVault(Mutex<Option<StoredSession>>);

#[async_trait]
impl SessionVault for MemoryVault {
    async fn load(&self) -> Result<Option<StoredSession>, VaultError> {
        Ok(self.0.lock().map_err(poisoned)?.clone())
    }

    async fn save(&self, session: &StoredSession) -> Result<(), VaultError> {
        *self.0.lock().map_err(poisoned)? = Some(session.clone());
        Ok(())
    }

    async fn delete(&self) -> Result<(), VaultError> {
        *self.0.lock().map_err(poisoned)? = None;
        Ok(())
    }
}

fn poisoned<T>(_: std::sync::PoisonError<T>) -> VaultError {
    VaultError("the vault's lock was poisoned".into())
}

/// A workspace that lives only on this device (ADR 0024, "Standalone
/// workspaces"). Its owner is a person made on the device; nothing here
/// is a way to sign in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalWorkspace {
    pub id: Uuid,
    pub name: String,
    pub owner_id: Uuid,
    pub owner_name: String,
    /// The owner's one role, Owner.
    pub role_id: Uuid,
    pub created_at: DateTime<Utc>,
    /// When it was last opened, so the app can start in the one used
    /// last. Absent in lists written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<DateTime<Utc>>,
    /// Its automatic backups (ADR 0024, "Automatic backups"): the folder's
    /// bookmark and how the last backup went. Never in a backup's manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_backup: Option<crate::auto_backup::AutoBackup>,
    /// The carried plugins without objects it enabled, such as the themes
    /// plugin (ADR 0047 §10); one with objects is enabled when they are in
    /// service. Not in a backup, so a restored workspace starts without.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enabled_plugins: Vec<String>,
    /// Its owner's arrival prompt on this device (ADR 0041 §13): off until
    /// they turn it on. Not in a backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrival: Option<ArrivalSettings>,
    /// The activities in progress its owner turned on for this device's
    /// lock screen (ADR 0054 §7): none until they turn one on. Not in a
    /// backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivitySettings>,
    /// The reminders its owner turned on for this device (ADR 0054 §7):
    /// none until they turn one on. Not in a backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminders: Option<ReminderSettings>,
    /// Its owner's yes that this phone sends where it is to its maps, for
    /// each way they ask for (ADR 0041 §10): no until they say it. Not in a
    /// backup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ways_from_here: bool,
    /// When the member last saved a backup of it from the export sheet, or
    /// when the backup it was restored from was made. Not in a backup's
    /// manifest, which says when it was made itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported_at: Option<DateTime<Utc>>,
    /// Whether its last backup was made under an earlier recovery key than
    /// its current one, so only that earlier key restores it. A fact, and
    /// nothing about either key. Not in a backup's manifest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub last_backup_earlier_key: bool,
}

impl LocalWorkspace {
    /// When its last backup was made, automatic or by hand; `None` when
    /// this device knows of none. A date still to come, kept while the
    /// device's clock was ahead, is none: it would hide every later backup.
    pub fn last_backup_at(&self) -> Option<DateTime<Utc>> {
        let now = Utc::now();
        let automatic = self
            .auto_backup
            .as_ref()
            .and_then(|auto| auto.last_backup_by(now));
        automatic.max(self.exported_at.filter(|at| *at <= now))
    }

    /// Whether the last backup this device knows of needs an earlier
    /// recovery key than the workspace's current one.
    pub fn last_backup_needs_earlier_key(&self) -> bool {
        self.last_backup_earlier_key && self.last_backup_at().is_some()
    }

    /// Keeps which key the last backup needs, as a backup made at `made_at`
    /// under the key `key_id` is kept. One older than the last one known
    /// changes nothing, nor does a current key that could not be read.
    fn note_backup_key(
        &mut self,
        made_at: DateTime<Utc>,
        key_id: &str,
        current: Option<&crate::backup::StoredBackupKey>,
    ) {
        if let Some(current) = current {
            if self.last_backup_at().is_none_or(|last| last <= made_at) {
                self.last_backup_earlier_key = current.key.id != key_id;
            }
        }
    }
}

/// The keychain entry that lists the device's local workspaces, apart
/// from the stored session.
#[async_trait]
pub trait LocalWorkspaces: Send + Sync {
    async fn load(&self) -> Result<Vec<LocalWorkspace>, VaultError>;
    async fn save(&self, workspaces: &[LocalWorkspace]) -> Result<(), VaultError>;
}

/// A list in memory, for tests: nothing survives the process.
#[derive(Default)]
pub struct MemoryLocalWorkspaces(Mutex<Vec<LocalWorkspace>>);

#[async_trait]
impl LocalWorkspaces for MemoryLocalWorkspaces {
    async fn load(&self) -> Result<Vec<LocalWorkspace>, VaultError> {
        Ok(self.0.lock().map_err(poisoned)?.clone())
    }

    async fn save(&self, workspaces: &[LocalWorkspace]) -> Result<(), VaultError> {
        *self.0.lock().map_err(poisoned)? = workspaces.to_vec();
        Ok(())
    }
}

/// Where local workspaces' database keys are kept, under keychain names of
/// their own. Unlike [`DatabaseKeys`], a key is made only when its
/// workspace is created: opening never makes one, so a workspace whose key
/// was destroyed cannot be opened again, empty, under its old name.
#[async_trait]
pub trait LocalKeyStore: Send + Sync {
    /// Makes and stores a new workspace's key, replacing none: a key that
    /// already exists is an error.
    async fn create(&self, workspace: Uuid) -> Result<(), KeyError>;
    /// The workspace's key, if it has one.
    async fn existing(&self, workspace: Uuid) -> Result<Option<DatabaseKey>, KeyError>;
    /// Forgets the workspace's key, as part of deleting it.
    async fn destroy(&self, workspace: Uuid) -> Result<(), KeyError>;
}

/// Local keys in memory, for tests: nothing survives the process.
#[derive(Default)]
pub struct MemoryLocalKeys(Mutex<std::collections::HashMap<Uuid, DatabaseKey>>);

impl MemoryLocalKeys {
    /// Whether a key is held for the workspace.
    pub fn holds(&self, workspace: Uuid) -> bool {
        self.0
            .lock()
            .map(|keys| keys.contains_key(&workspace))
            .unwrap_or(true)
    }

    /// Whether no key is held.
    pub fn is_empty(&self) -> bool {
        self.0.lock().map(|keys| keys.is_empty()).unwrap_or(false)
    }
}

#[async_trait]
impl LocalKeyStore for MemoryLocalKeys {
    async fn create(&self, workspace: Uuid) -> Result<(), KeyError> {
        let mut keys = self.0.lock().map_err(|_| KeyError::Unavailable)?;
        if keys.contains_key(&workspace) {
            return Err(KeyError::Unavailable);
        }
        keys.insert(workspace, DatabaseKey::generate());
        Ok(())
    }

    async fn existing(&self, workspace: Uuid) -> Result<Option<DatabaseKey>, KeyError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .get(&workspace)
            .cloned())
    }

    async fn destroy(&self, workspace: Uuid) -> Result<(), KeyError> {
        self.0
            .lock()
            .map_err(|_| KeyError::Unavailable)?
            .remove(&workspace);
        Ok(())
    }
}

/// The storage layer's view of local keys: a missing key is unavailable,
/// never made.
struct ExistingKeys(Arc<dyn LocalKeyStore>);

#[async_trait]
impl DatabaseKeys for ExistingKeys {
    async fn key(&self, tenant_id: Uuid) -> Result<DatabaseKey, KeyError> {
        self.0
            .existing(tenant_id)
            .await?
            .ok_or(KeyError::Unavailable)
    }

    async fn destroy(&self, tenant_id: Uuid) -> Result<(), KeyError> {
        self.0.destroy(tenant_id).await
    }
}

/// Opens the system browser at the sign-in URL.
pub trait Browser: Send + Sync {
    fn open(&self, url: &str) -> Result<(), String>;
}

/// The redirect the browser delivers at the end of a sign-in.
pub type PendingRedirect = Pin<Box<dyn Future<Output = Result<Url, String>> + Send>>;

/// Where the app receives its redirect. [`Redirects::prepare`] starts
/// listening before the browser opens, so the redirect cannot arrive first.
#[async_trait]
pub trait Redirects: Send + Sync {
    async fn prepare(&self) -> Result<PendingRedirect, String>;
}

/// A desktop app's redirect: plain HTTP to a loopback address (RFC 8252
/// §7.3), on the port registered in `platform.devices.redirect_uris`.
pub struct LoopbackRedirects {
    address: SocketAddr,
    path: String,
}

impl LoopbackRedirects {
    /// `redirect_uri` is the registered URI, such as
    /// `http://127.0.0.1:47185/callback`.
    pub fn new(redirect_uri: &str) -> Result<Self, String> {
        let url = Url::parse(redirect_uri).map_err(|error| error.to_string())?;
        let host = match url.host() {
            Some(url::Host::Ipv4(ip)) if ip.is_loopback() => std::net::IpAddr::V4(ip),
            Some(url::Host::Ipv6(ip)) if ip.is_loopback() => std::net::IpAddr::V6(ip),
            _ => return Err("the redirect URI is not a loopback address".into()),
        };
        let port = url
            .port()
            .ok_or_else(|| "the redirect URI names no port".to_owned())?;
        if url.scheme() != "http" {
            return Err("a loopback redirect URI is plain HTTP".into());
        }
        Ok(Self {
            address: SocketAddr::new(host, port),
            path: url.path().to_owned(),
        })
    }
}

#[async_trait]
impl Redirects for LoopbackRedirects {
    async fn prepare(&self) -> Result<PendingRedirect, String> {
        let listener = tokio::net::TcpListener::bind(self.address)
            .await
            .map_err(|error| format!("port {} is in use: {error}", self.address.port()))?;
        let address = self.address;
        let path = self.path.clone();
        Ok(Box::pin(async move {
            loop {
                let (mut stream, _) = listener.accept().await.map_err(|error| error.to_string())?;
                let target = match read_request_target(&mut stream).await {
                    Some(target) => target,
                    None => continue,
                };
                let Ok(url) = Url::parse(&format!("http://{address}{target}")) else {
                    continue;
                };
                if url.path() != path {
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                        .await;
                    continue;
                }
                let page = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Limiara</title>\
                    <p>You can close this tab and return to the Limiara app.</p></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncache-control: no-store\r\n\
                     referrer-policy: no-referrer\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{page}",
                    page.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
                return Ok(url);
            }
        }))
    }
}

/// The target of a `GET` request line, such as `/callback?code=…`.
async fn read_request_target(stream: &mut tokio::net::TcpStream) -> Option<String> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if read == 0 || buffer.len() + read > REDIRECT_MAX {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let head = std::str::from_utf8(&buffer).ok()?;
    let mut line = head.lines().next()?.split_whitespace();
    (line.next()? == "GET").then_some(())?;
    let target = line.next()?;
    target.starts_with('/').then(|| target.to_owned())
}

// --- Status ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// No workspace on the device.
    #[default]
    SignedOut,
    /// Waiting for the member to sign in in the browser.
    Browser,
    /// Signed in; the first sync is bringing the workspace down.
    Syncing,
    /// The replica is open.
    Ready,
    /// The demonstration workspace is open, with no server.
    Demo,
    /// A local workspace is open: no server, no sync, no assistant.
    Local,
    /// The workspace is closed and its replica, key and session are being
    /// deleted; signing in waits until they are gone.
    SigningOut,
}

/// The offline lease, for the shell's warning.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeaseStatus {
    pub expires_at: Option<DateTime<Utc>>,
    pub locked: bool,
}

/// What a held sync waits for, from the member's settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncHold {
    /// A network other than mobile data: syncing on mobile data is off.
    MobileData,
    /// Power: syncing only while charging is on.
    Power,
}

/// What the shell shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    pub phase: Phase,
    /// Why the device is signed out, or what just happened.
    pub notice: Option<String>,
    pub server: Option<String>,
    pub workspace: Option<String>,
    pub member: Option<String>,
    pub last_synced_at: Option<DateTime<Utc>>,
    /// Why the last sync did not finish; the app keeps retrying.
    pub sync_error: Option<String>,
    pub lease: Option<LeaseStatus>,
    /// Syncing waits, because of the member's settings: see
    /// [`Status::sync_held_for`].
    pub sync_held: bool,
    /// What syncing waits for, while it is held.
    pub sync_held_for: Option<SyncHold>,
    /// The open local workspace's id, so the app can offer to delete it.
    pub local_id: Option<Uuid>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SignInError {
    #[error("enter the workspace address from Settings → Devices on the web")]
    InvalidAddress,
    #[error("a workspace is already open on this device")]
    Busy,
    /// The address names a workspace that is local to this device. A server
    /// never opens, overwrites or wipes a local workspace.
    #[error("that workspace is a local workspace on this device; open it from the list instead")]
    LocalWorkspace,
}

/// Why a local workspace could not be created, opened or deleted.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LocalError {
    #[error("a workspace is already open on this device")]
    Busy,
    #[error("enter a name of 1 to {LOCAL_NAME_MAX} characters, without control characters")]
    InvalidName,
    #[error("enter your name, of 1 to {LOCAL_NAME_MAX} characters, without control characters")]
    InvalidOwnerName,
    #[error("there is no such local workspace on this device")]
    NotFound,
    #[error("this workspace's files are no longer on this device")]
    Missing,
    #[error("the device's storage is unavailable: {0}")]
    Storage(String),
    #[error("no local workspace is open")]
    NotOpen,
    #[error("enter the recovery key that was shown when this backup's key was made")]
    RecoveryKeyNeeded,
    #[error("that is not a recovery key: it has 32 letters and digits, in eight groups of four")]
    RecoveryKeyInvalid,
    #[error("the recovery key is wrong, or the file is not a backup")]
    NotABackup,
    #[error("the backup was made by a newer version of the app; update the app, then restore it")]
    BackupTooNew,
    #[error("this workspace is already on this device; delete it first, then restore the backup")]
    AlreadyHere,
    #[error("this workspace was already on this device, but missing from the list; it is listed again, unchanged, with automatic backups and reminders off. Open it, or delete it and then restore the backup with its recovery key")]
    Found,
    #[error("the backup was not restored: this device has files of this workspace that it cannot open, and they were left alone. Restore the backup on another device, and do not delete the app before you have asked for help")]
    FilesUnreadable,
    #[error("this app does not carry that plugin")]
    UnknownPlugin,
    #[error("the plugin could not be set up in this workspace")]
    PluginRefused,
    #[error("make this workspace's recovery key first, then back it up")]
    RecoveryKeyFirst,
    #[error("this device cannot keep backup keys for your other devices")]
    KeySharingUnavailable,
}

impl LocalError {
    /// The stable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Busy => "local.busy",
            Self::InvalidName => "local.name_invalid",
            Self::InvalidOwnerName => "local.owner_name_invalid",
            Self::NotFound => "local.not_found",
            Self::Missing => "local.files_missing",
            Self::Storage(_) => "local.storage_unavailable",
            Self::NotOpen => "local.not_open",
            Self::RecoveryKeyNeeded => "local.recovery_key_needed",
            Self::RecoveryKeyInvalid => "local.recovery_key_invalid",
            Self::NotABackup => "local.backup_unreadable",
            Self::BackupTooNew => "local.backup_too_new",
            Self::AlreadyHere => "local.backup_already_here",
            Self::Found => "local.workspace_found",
            Self::FilesUnreadable => "local.files_unreadable",
            Self::UnknownPlugin => "local.plugin_unknown",
            Self::PluginRefused => "local.plugin_refused",
            Self::RecoveryKeyFirst => "local.recovery_key_first",
            Self::KeySharingUnavailable => "local.key_sharing_unavailable",
        }
    }
}

/// The longest workspace or owner name, in characters.
pub const LOCAL_NAME_MAX: usize = 80;

/// `name`, trimmed, if it is a valid workspace or owner name: 1 to
/// [`LOCAL_NAME_MAX`] characters, without control or invisible formatting
/// characters.
pub fn local_name(name: &str) -> Option<String> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= LOCAL_NAME_MAX
        && !name
            .chars()
            .any(|character| character.is_control() || invisible(character)))
    .then(|| name.to_owned())
}

/// Characters that change how text around them looks without showing
/// themselves: direction overrides and isolates, zero-width characters and
/// the like. A name with them could pass for another workspace's.
pub(crate) fn invisible(character: char) -> bool {
    matches!(
        character,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
    )
}

/// The server and workspace from a workspace address, such as
/// `https://limiara.example.com/workspaces/018f…`.
pub fn parse_address(address: &str) -> Result<(String, Uuid), SignInError> {
    let url = Url::parse(address.trim()).map_err(|_| SignInError::InvalidAddress)?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(SignInError::InvalidAddress);
    }
    let workspace = url
        .path_segments()
        .and_then(|segments| {
            segments
                .filter_map(|segment| Uuid::parse_str(segment).ok())
                .next_back()
        })
        .ok_or(SignInError::InvalidAddress)?;
    Ok((url.origin().ascii_serialization(), workspace))
}

// --- Controller --------------------------------------------------------------

/// What the device has of a local workspace that is not listed.
enum Leftover {
    /// Nothing anybody could miss.
    Nothing,
    /// A database that opens and holds tables.
    Workspace,
    /// A database that its key does not open.
    Unreadable,
}

/// What the app tells the server about itself.
#[derive(Debug, Clone)]
pub struct AppSettings {
    /// This build's registered redirect URI.
    pub redirect_uri: String,
    /// Shown in the member's device list.
    pub device_name: String,
    /// `ios`, `android` or `desktop`.
    pub platform: String,
}

/// The platform's parts.
pub struct Services {
    pub vault: Arc<dyn SessionVault>,
    pub keys: Arc<dyn DatabaseKeys>,
    /// The list of local workspaces: its own keychain entry.
    pub local_workspaces: Arc<dyn LocalWorkspaces>,
    /// Local workspaces' database keys, under keychain names of their own,
    /// apart from the synced replica's [`Services::keys`].
    pub local_keys: Arc<dyn LocalKeyStore>,
    /// Local workspaces' backup keys (ADR 0024, "Export to Files and
    /// backup to a folder"), apart from their own keys.
    pub backup_keys: Arc<dyn crate::backup::BackupKeyStore>,
    /// The folders automatic backups go to ("Automatic backups").
    pub backup_folders: Arc<dyn crate::auto_backup::BackupFolders>,
    pub browser: Arc<dyn Browser>,
    pub redirects: Arc<dyn Redirects>,
}

struct Active {
    generation: u64,
    workspace: Uuid,
    files: Arc<SqliteTenantDatabases>,
    engine: ObjectService,
    session: Arc<DeviceSession>,
    sink: Arc<Sink>,
    /// Where the workspace reports to the change feed.
    tap: FeedTap,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<()>>,
    /// Rereads the lease for the change feed ([`watch_lease`]).
    lease_task: Option<JoinHandle<()>>,
    /// Asks [`read_local_writes`] for a read of the change log.
    reads: LocalWrites,
    /// Reads the change log for the feed ([`read_local_writes`]), stopped
    /// with the rest before the workspace's storage is deleted.
    reader_task: Option<JoinHandle<()>>,
    /// Rereads the member's profile ([`Controller::watch_profile`]).
    profile_task: Option<JoinHandle<()>>,
    /// Background wakes in flight ([`Controller::wake`]), stopped with the
    /// rest before the workspace's storage is deleted.
    wakes: Vec<JoinHandle<()>>,
}

/// Stores each rotated refresh token and passes the offline limit to the
/// replica.
struct Sink {
    vault: Arc<dyn SessionVault>,
    engine: ObjectService,
    stored: tokio::sync::Mutex<StoredSession>,
    /// Set before the workspace is forgotten, so a refresh still in flight
    /// cannot store the session again after sign-out or a wipe.
    closed: std::sync::atomic::AtomicBool,
    /// Held while the member's profile is reread and applied, so two
    /// rereadings never apply the older answer last.
    profile: tokio::sync::Mutex<()>,
    /// Where the sync loop takes a new engine from, once it exists.
    handoff: std::sync::OnceLock<platform_sync::EngineHandoff>,
    /// The profile in `stored` is newer than the one the vault holds: the
    /// save that follows a reread failed, or was dropped with the request
    /// that asked for it. The next reread saves it.
    profile_unsaved: std::sync::atomic::AtomicBool,
}

/// Rereads the member's profile for the sync loop when the server says
/// their access changed (ADR 0024, "Access that changes without a
/// definition"): the bridge and the loop then act as the member the server
/// describes before the loop takes the definitions again.
struct ProfileRefresh {
    controller: std::sync::Weak<Controller>,
    /// The workspace's opening, set once it has one; nothing is reread
    /// before then.
    generation: std::sync::OnceLock<u64>,
    session: Arc<DeviceSession>,
    sink: Arc<Sink>,
    store: Arc<dyn ObjectStore>,
    tap: FeedTap,
}

#[async_trait]
impl platform_sync::MemberRefresh for ProfileRefresh {
    async fn refresh(&self) -> Result<(), SyncError> {
        let (Some(controller), Some(generation)) =
            (self.controller.upgrade(), self.generation.get())
        else {
            return Ok(());
        };
        controller
            .reread_profile(
                *generation,
                &self.session,
                &self.sink,
                &self.store,
                &self.tap,
            )
            .await
            .map_err(SyncError::from)
    }
}

#[async_trait]
impl TokenSink for Sink {
    async fn rotated(&self, tokens: &Tokens) -> Result<(), AuthError> {
        let mut stored = self.stored.lock().await;
        if self.closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        stored.refresh_token = tokens.refresh_token.clone();
        stored.offline_limit_seconds = tokens.offline_limit_seconds;
        let limit = self
            .engine
            .set_offline_limit(tokens.offline_limit_seconds)
            .await;
        self.vault
            .save(&stored)
            .await
            .map_err(|error| AuthError::Storage(error.0))?;
        limit
            .map(|_| ())
            .map_err(|error| AuthError::Storage(error.to_string()))
    }
}

/// The app's one workspace: signed out, signing in, or open.
pub struct Controller {
    /// This controller, for the task that empties a local workspace's
    /// recycle bins.
    me: std::sync::Weak<Controller>,
    /// The wall clock local workspaces read
    /// ([`Controller::set_wall_clock`]); the system's when it is not set.
    wall_clock: std::sync::OnceLock<Arc<dyn platform_objects::WallClock>>,
    /// Checks the open local workspace's clock and empties its recycle bins
    /// ([`Controller::empty_recycle_bins`]).
    removal_task: Mutex<Option<JoinHandle<()>>>,
    /// Asks that task for a pass before its hour is up.
    removal_ask: Arc<tokio::sync::Notify>,
    directory: PathBuf,
    settings: AppSettings,
    services: Services,
    status: Mutex<Status>,
    bridge: RwLock<Option<Bridge>>,
    sync: RwLock<Option<Arc<SyncClient<HttpTransport>>>>,
    active: tokio::sync::Mutex<Option<Active>>,
    attempt: Mutex<Option<JoinHandle<()>>>,
    generation: AtomicU64,
    /// The bridge the first sync opens, rebuilt when the member's profile
    /// changes before then.
    prepared: Mutex<Option<Bridge>>,
    /// The platform's push token ([`Controller::register_push`]), sent to
    /// the server whenever a workspace opens.
    push: Mutex<Option<(PushProvider, String)>>,
    /// The change feed and the route context (ADR 0034 §9).
    local: LocalServices,
    /// The local workspaces' ids, read at [`Controller::resume`] and kept
    /// with the list, so a sign-in can refuse one at once.
    local_ids: Mutex<Vec<Uuid>>,
    /// How many wait for `local_open` to close or lock the workspace
    /// ([`Controller::local_open_to_close`]). A purge batch stops for them.
    local_closing: tokio::sync::watch::Sender<usize>,
    /// The open local workspace's id and files.
    local_open: tokio::sync::Mutex<Option<(Uuid, Arc<SqliteTenantDatabases>)>>,
    /// Whether syncing may use the network now: false while the member's
    /// settings hold it (mobile data, or not charging).
    sync_gate: watch::Sender<bool>,
    /// The network is metered (mobile data or a personal hotspot).
    metered: std::sync::atomic::AtomicBool,
    /// The member's preference: sync on mobile data too.
    sync_on_mobile_data: std::sync::atomic::AtomicBool,
    /// The device is charging, or the platform does not say.
    charging: std::sync::atomic::AtomicBool,
    /// The member's preference: sync only while charging.
    sync_only_while_charging: std::sync::atomic::AtomicBool,
    /// The local workspaces' files: one instance for every open and wipe,
    /// so a wipe also closes what a request still in flight reopened. It
    /// opens only files that exist, and never makes a key.
    local_files: Arc<SqliteTenantDatabases>,
    /// The local workspaces being created or restored, and the server's
    /// being deleted, for the next launch should the app end meanwhile.
    starting: Unfinished,
    wiping: Unfinished,
    /// Deletes the files the open local workspace no longer holds.
    file_sweep: crate::file_sweep::FileSweep,
    /// Keeps the images on their way to its records.
    file_saves: Arc<crate::file_saves::FileSaves>,
    /// Counts sign-in attempts, so a finished or cancelled one cannot
    /// reset what came after it.
    sign_in_attempt: AtomicU64,
    /// Told when each action starts and ends, for the platform's battery
    /// reports ([`Controller::set_marks`]).
    marks: std::sync::OnceLock<Arc<dyn crate::marks::ActionMarks>>,
    /// The open local workspace changed since its last automatic backup.
    changed_since_backup: Arc<std::sync::atomic::AtomicBool>,
    /// The launch asked for the most recent local workspace and it could
    /// not be opened: tried once more when the app is first seen unlocked.
    recent_local_missed: std::sync::atomic::AtomicBool,
    /// Held while the app's coming forward is acted on, so two plugins
    /// that both report it do not reopen a workspace twice at once.
    forward: tokio::sync::Mutex<()>,
    /// The open local workspace's enabled plugins without objects, shared
    /// with its bridge (ADR 0047 §10).
    local_objectless_plugins: Arc<std::sync::RwLock<Vec<String>>>,
    /// Held through each automatic backup, so two never write at once.
    /// Taken before `local_open`, never after it.
    backup_writing: tokio::sync::Mutex<()>,
    /// Backups copied as a workspace closed, on their way to the folder, and
    /// those asked for by a new recovery key.
    deliveries: Mutex<Vec<JoinHandle<()>>>,
    /// Where automatic backups are copied before they reach the folder:
    /// this device directory's own place in the temporary directory,
    /// emptied at launch.
    backup_scratch: PathBuf,
    /// Where the battery summaries to share come from, on a device that
    /// keeps them ([`Controller::set_energy_days`]).
    energy_days: std::sync::OnceLock<Arc<dyn EnergyDays>>,
    /// Held through each exchange with the server about the battery
    /// summaries, so an upload and the deletion that follows it never
    /// cross.
    energy_lock: tokio::sync::Mutex<()>,
    /// What the open workspace's sharing did since it opened.
    energy_runtime: Mutex<EnergyRuntime>,
    /// The open workspace shares its summaries, or has a deletion to send:
    /// read after every sync without waiting on a lock.
    energy_wanted: std::sync::atomic::AtomicBool,
    /// A share started after a sync is still running.
    energy_running: std::sync::atomic::AtomicBool,
    /// How many shares run in tasks of their own.
    energy_tasks: watch::Sender<usize>,
    /// The shares running in tasks of their own, which sign-out stops.
    energy_shares: Mutex<Vec<tokio::task::AbortHandle>>,
}

/// One share running in a task of its own: dropped when the task ends,
/// however it ends, it uncounts the share and, for a round
/// `share_energy_when_due` started, unmarks it, so a panic can neither
/// stop sharing until the app restarts nor hold `energy_settled` forever.
struct EnergyTask {
    controller: Arc<Controller>,
    round: bool,
}

impl Drop for EnergyTask {
    fn drop(&mut self) {
        if self.round {
            self.controller
                .energy_running
                .store(false, Ordering::SeqCst);
        }
        self.controller
            .energy_tasks
            .send_modify(|tasks| *tasks = tasks.saturating_sub(1));
    }
}

/// What sharing the battery summaries did since the workspace opened: kept
/// in memory only.
#[derive(Debug, Default)]
struct EnergyRuntime {
    /// When the last attempt finished, and whether it failed.
    attempted: Option<(tokio::time::Instant, bool)>,
    last_sent_at: Option<DateTime<Utc>>,
    problem: Option<String>,
}

/// Why an open local workspace is being closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Closing {
    /// The member closed or deleted it, or signed out.
    ByMember,
    /// The app is quitting; the workspace is theirs to find again.
    Quitting,
}

/// What an exchange about the battery summaries ended with.
enum EnergyOutcome {
    Done,
    /// Nothing more to do until the next round, though the server refused
    /// a day: the problem is shown, but retrying soon would only read the
    /// reports to send nothing.
    Refused(String),
    Failed(String),
    Wipe,
}

/// An automatic backup made under `local_open`, to be written to its
/// folder after.
enum PreparedBackup {
    NotDue(crate::auto_backup::AutoBackup),
    Copied {
        workspace: Uuid,
        folder: crate::auto_backup::BackupFolder,
        copy: Result<FolderCopy, crate::auto_backup::BackupProblem>,
        at: DateTime<Utc>,
    },
}

/// The encrypted copy an automatic backup hands to the folder.
struct FolderCopy {
    /// Its own directory, deleted once the folder has it.
    scratch: PathBuf,
    path: PathBuf,
    name: String,
    set_id: String,
    key_id: String,
}

/// Changes the entry's automatic backups, answering them as changed.
fn change_auto(
    entry: &mut LocalWorkspace,
    change: impl FnOnce(&mut crate::auto_backup::AutoBackup),
) -> crate::auto_backup::AutoBackup {
    let mut auto = entry.auto_backup.take().unwrap_or_default();
    change(&mut auto);
    entry.auto_backup = (auto != crate::auto_backup::AutoBackup::default()).then(|| auto.clone());
    auto
}

/// How often the open local workspace's clock is checked and its recycle
/// bins are emptied (ADR 0055 §5).
const EMPTY_BINS_EVERY: Duration = Duration::from_secs(60 * 60);

/// How long the platform may take to write a backup into its folder, or
/// to delete older ones.
const FOLDER_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

fn remove_scratch(scratch: &std::path::Path) {
    if let Err(error) = std::fs::remove_dir_all(scratch) {
        if error.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(kind = %error.kind(), "a backup's temporary copy could not be deleted");
        }
    }
}

/// The temporary directory's place for `directory`'s automatic backups:
/// named by a digest of the path, so two device directories never share
/// one, and emptied at launch.
fn backup_scratch(directory: &std::path::Path) -> PathBuf {
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        directory.to_string_lossy().as_bytes(),
    );
    let name: String = digest.as_ref()[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    std::env::temp_dir().join("workspace-backups").join(name)
}

/// One who waits to close the open local workspace, counted while it does.
struct LocalClosing<'a>(&'a tokio::sync::watch::Sender<usize>);

impl<'a> LocalClosing<'a> {
    fn new(waiting: &'a tokio::sync::watch::Sender<usize>) -> Self {
        waiting.send_modify(|waiting| *waiting += 1);
        Self(waiting)
    }
}

impl Drop for LocalClosing<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|waiting| *waiting -= 1);
    }
}

/// What a background wake did ([`Controller::wake`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeOutcome {
    /// No workspace is open; nothing to sync.
    NoWorkspace,
    /// The sync finished within its budget.
    Synced,
    /// The budget ran out; what was stored stays stored, and the next sync
    /// carries on.
    OutOfTime,
    /// The server asked for the device to be wiped, and it was.
    Wiped,
    /// The member's settings hold syncing now (mobile data, or not
    /// charging): nothing was synced.
    Held,
}

fn message(error: &AuthError) -> String {
    match error {
        AuthError::Refused(_) => "The sign-in was cancelled in the browser.".into(),
        AuthError::StateMismatch => "The browser returned another sign-in. Try again.".into(),
        AuthError::InvalidGrant(detail) => format!("The server refused the sign-in: {detail}."),
        AuthError::InvalidServer => "That address is not a Limiara server.".into(),
        AuthError::Transport(_) => {
            "The server could not be reached. Check the address and your connection.".into()
        }
        AuthError::WipeRequired => WIPED.into(),
        other => format!("The sign-in failed: {other}."),
    }
}

impl Controller {
    /// `directory` holds the device's encrypted workspace files.
    pub fn new(
        directory: impl Into<PathBuf>,
        settings: AppSettings,
        services: Services,
    ) -> Arc<Self> {
        let directory = directory.into();
        // Whatever an automatic backup cut short left behind: encrypted,
        // but not to be kept.
        let backup_scratch = backup_scratch(&directory);
        let _ = std::fs::remove_dir_all(&backup_scratch);
        let changed_since_backup = Arc::new(std::sync::atomic::AtomicBool::default());
        let local_files = Arc::new(
            SqliteTenantDatabases::new(
                directory.join(LOCAL_DIRECTORY),
                &crate::positions::store::file_migrations(),
            )
            .with_keys(Arc::new(ExistingKeys(services.local_keys.clone())))
            .existing_only()
            .clearing_in_copies(crate::positions::store::COPY_CLEARED_TABLES)
            .with_file_keys_in(platform_objects::store::sqlite::FILE_KEYS_TABLE)
            .clearing_in_restored(crate::positions::store::RESTORE_CLEARED_TABLES),
        );
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            wall_clock: std::sync::OnceLock::new(),
            removal_task: Mutex::new(None),
            removal_ask: Arc::default(),
            starting: Unfinished::starting(directory.join(LOCAL_DIRECTORY)),
            wiping: Unfinished::wiping(directory.join(WIPING_DIRECTORY)),
            directory,
            services,
            status: Mutex::new(Status::default()),
            bridge: RwLock::new(None),
            sync: RwLock::new(None),
            active: tokio::sync::Mutex::new(None),
            attempt: Mutex::new(None),
            generation: AtomicU64::new(0),
            prepared: Mutex::new(None),
            push: Mutex::new(None),
            local_ids: Mutex::new(Vec::new()),
            local_closing: Default::default(),
            local_open: tokio::sync::Mutex::new(None),
            local_files,
            file_sweep: Default::default(),
            sign_in_attempt: AtomicU64::new(0),
            marks: std::sync::OnceLock::new(),
            file_saves: Arc::new(crate::file_saves::FileSaves::new(
                changed_since_backup.clone(),
            )),
            changed_since_backup,
            recent_local_missed: std::sync::atomic::AtomicBool::new(false),
            forward: tokio::sync::Mutex::new(()),
            local_objectless_plugins: Arc::default(),
            backup_writing: tokio::sync::Mutex::new(()),
            deliveries: Mutex::new(Vec::new()),
            backup_scratch,
            energy_days: std::sync::OnceLock::new(),
            energy_lock: tokio::sync::Mutex::new(()),
            energy_runtime: Mutex::new(EnergyRuntime::default()),
            energy_wanted: std::sync::atomic::AtomicBool::new(false),
            energy_running: std::sync::atomic::AtomicBool::new(false),
            energy_tasks: watch::channel(0).0,
            energy_shares: Mutex::new(Vec::new()),
            sync_gate: watch::channel(true).0,
            metered: std::sync::atomic::AtomicBool::new(false),
            sync_on_mobile_data: std::sync::atomic::AtomicBool::new(true),
            charging: std::sync::atomic::AtomicBool::new(true),
            sync_only_while_charging: std::sync::atomic::AtomicBool::new(false),
            local: LocalServices::with_assistant(
                crate::feed::ReplicaFeed::default(),
                crate::route::RouteContext::default(),
                match settings.platform.as_str() {
                    "ios" => Some(platform_objects::Assistant::Siri),
                    "android" => Some(platform_objects::Assistant::Gemini),
                    _ => None,
                },
                Arc::new(SystemClock),
            ),
            settings,
        })
    }

    /// Marks each sync step and local workspace action from now on, for the
    /// platform's battery reports. Set once, before [`Controller::resume`]:
    /// a workspace already syncing keeps its client unmarked.
    pub fn set_marks(&self, marks: Arc<dyn crate::marks::ActionMarks>) {
        let _ = self.marks.set(marks);
    }

    /// How the platform protects the local workspaces' files while the
    /// device is locked. Set once, before [`Controller::resume`]: without
    /// it an iPhone keeps no files.
    pub fn set_file_protection(&self, protection: Arc<dyn crate::FileProtection>) {
        self.local_files.files().set_protection(protection);
    }

    /// What makes a signature sent by the page safe to store (ADR 0055 §6).
    /// Set once; without it none is taken.
    pub fn set_signature_images(&self, images: Arc<dyn crate::SignatureImages>) {
        self.file_saves.set_signature_images(images);
    }

    pub(crate) fn file_saves(&self) -> &Arc<crate::file_saves::FileSaves> {
        &self.file_saves
    }

    /// The wall clock local workspaces read for the times of their changes
    /// and for when their recycle bins are emptied. Set once, before a
    /// local workspace is opened; tests move it.
    pub fn set_wall_clock(&self, clock: Arc<dyn platform_objects::WallClock>) {
        let _ = self.wall_clock.set(clock);
    }

    fn wall_clock(&self) -> Arc<dyn platform_objects::WallClock> {
        self.wall_clock
            .get()
            .cloned()
            .unwrap_or_else(|| Arc::new(platform_objects::SystemWallClock))
    }

    /// The marks, if the app set them.
    pub fn marks(&self) -> Option<&Arc<dyn crate::marks::ActionMarks>> {
        self.marks.get()
    }

    fn mark(&self, action: crate::marks::Action) -> crate::marks::Mark {
        crate::marks::Mark::begin(self.marks.get(), action)
    }

    /// The change feed and the route context the open workspace reports to.
    pub fn local_services(&self) -> &LocalServices {
        &self.local
    }

    /// The handles a native plugin gets for what it declared (ADR 0024 §6,
    /// ADR 0034 §9): the shell calls this when it builds the plugin.
    pub fn grant(&self, declaration: &PluginDeclaration) -> PluginGrant {
        self.local.grant(declaration)
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        if let Ok(mut status) = self.status.lock() {
            change(&mut status);
        }
    }

    fn phase(&self) -> Phase {
        self.status
            .lock()
            .map(|status| status.phase)
            .unwrap_or_default()
    }

    fn set_bridge(&self, bridge: Option<Bridge>) {
        // The assistant bridge answers from a signed-in, open workspace
        // only; the demonstration workspace has no member to answer as.
        match &bridge {
            Some(bridge) if self.phase() == Phase::Ready => {
                let sync = self.sync.read().ok().and_then(|sync| sync.clone());
                let pushed: Option<crate::assistant::PushNudge> = sync.map(|sync| {
                    Arc::new(move || sync.local_change()) as crate::assistant::PushNudge
                });
                self.local.assistant().open(bridge, pushed);
            }
            _ => self.local.assistant().signed_out(),
        }
        // The arrival prompt reads a signed-in or a local workspace as its
        // member; the demonstration has no schedule to arrive at. Without
        // a workspace it reads nothing, and what the phone watches stays
        // until the member closes the workspace or the app, unlocked,
        // finds none open (`arrival_foreground`).
        match &bridge {
            Some(bridge) if matches!(self.phase(), Phase::Ready | Phase::Local) => {
                self.local.arrival().opened(bridge.host().engine().clone());
                // The activity in progress reads the same workspaces, as
                // the same member (ADR 0054 §2).
                self.local.activity().opened(bridge.host().engine().clone());
                self.local
                    .reminders()
                    .opened(bridge.host().engine().clone());
                // Before those that ask it where an address is.
                self.local
                    .positions()
                    .opened(bridge.host().engine().clone());
                // And so does the map (ADR 0041 §10).
                self.local.maps().opened(bridge.host().engine().clone());
            }
            _ => {
                self.local.arrival().detached();
                // What the phone shows stays until the app knows better.
                self.local.activity().detached();
                self.local.reminders().detached();
                // The map is part of the page: with no workspace, none.
                self.local.maps().closed();
                self.local.positions().closed();
            }
        }
        if let Ok(mut slot) = self.bridge.write() {
            *slot = bridge;
        }
    }

    /// The member's arrival prompt settings on this device.
    pub fn arrival_settings(&self) -> ArrivalSettings {
        self.local.arrival().settings()
    }

    /// Changes the member's arrival prompt on this device and keeps it
    /// with the stored session or the local workspace's entry, never in
    /// the workspace. Turning it off empties what the phone watches.
    ///
    /// `change` is given the settings as they are kept, and what it answers
    /// is saved and put in force under the same lock: two changes at once
    /// both count, so one of the language never turns back on what the
    /// member is turning off. `None` changes nothing: the workspace or the
    /// setting the change was meant for is no longer there.
    pub async fn change_arrival_settings(
        &self,
        change: impl FnOnce(&ArrivalSettings) -> Option<ArrivalSettings> + Send,
    ) -> Result<(), ArrivalSettingsError> {
        let not_saved = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "the arrival setting was not kept");
            ArrivalSettingsError::NotSaved
        };
        let sink = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|active| active.sink.clone());
        if let Some(sink) = sink {
            let mut stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return Err(ArrivalSettingsError::NoWorkspace);
            }
            let settings = change(&stored.arrival).ok_or(ArrivalSettingsError::NoWorkspace)?;
            let before = std::mem::replace(&mut stored.arrival, settings.clone());
            if let Err(error) = self.services.vault.save(&stored).await {
                stored.arrival = before;
                return Err(not_saved(&error));
            }
            self.local.arrival().set_settings(settings);
        } else {
            let open = self.local_open.lock().await;
            let Some((id, _)) = open.as_ref() else {
                return Err(ArrivalSettingsError::NoWorkspace);
            };
            let mut workspaces = self
                .read_local_list()
                .await
                .map_err(|error| not_saved(&error))?;
            let entry = workspaces
                .iter_mut()
                .find(|local| local.id == *id)
                .ok_or(ArrivalSettingsError::NoWorkspace)?;
            let settings = change(&entry.arrival.clone().unwrap_or_default())
                .ok_or(ArrivalSettingsError::NoWorkspace)?;
            entry.arrival = (!settings.is_default()).then(|| settings.clone());
            self.save_local_list(&workspaces)
                .await
                .map_err(|error| not_saved(&error))?;
            self.local.arrival().set_settings(settings);
        }
        self.local.arrival().refresh().await;
        Ok(())
    }

    /// The app came in front of the member on an unlocked phone. A launch
    /// behind a locked phone may have found nothing it could open: what it
    /// tried is tried again now, once the phone can be read. Then, with no
    /// workspace open nothing is watched; with one, what is watched is
    /// read again.
    pub async fn arrival_foreground(self: &Arc<Self>) {
        // One at a time: the arrival prompt's plugin and the activity's
        // both say when the app came forward.
        let _one = self.forward.lock().await;
        if self.phase() == Phase::SignedOut {
            // The launch's own reopening: it does nothing when no session
            // is kept or a workspace is open.
            self.resume().await;
        }
        if self.recent_local_missed.swap(false, Ordering::SeqCst)
            && self.phase() == Phase::SignedOut
            && self.open_recent_local().await.is_err()
        {
            // Asked for once more only: the member opens it themselves.
            self.recent_local_missed.store(false, Ordering::SeqCst);
        }
        if self.phase() == Phase::SignedOut {
            self.local.arrival().settle();
        }
        self.local.arrival().ask();
        self.removal_ask.notify_one();
    }

    /// The activities in progress the member turned on for this device.
    pub fn activity_settings(&self) -> ActivitySettings {
        self.local.activity().settings()
    }

    /// Turns the activity in progress `activity` on or off for the member
    /// on this device, in `language` when one is given, and keeps it with
    /// the stored session or the local workspace's entry, never in the
    /// workspace. Turning it off ends what the phone shows, whatever can
    /// be read. With no `activity`, only the language changes.
    pub async fn set_activity(
        &self,
        activity: Option<(&str, bool)>,
        language: Option<String>,
    ) -> Result<(), ActivitySettingsError> {
        // Only what the open workspace declares for this member can be
        // turned on; anything can be turned off.
        if let Some((activity, true)) = activity {
            if !self.local.activity().offers(activity) {
                self.local.activity().refresh().await;
                if !self.local.activity().offers(activity) {
                    return Err(ActivitySettingsError::NotOffered);
                }
            }
        }
        let changed = |kept: &ActivitySettings| {
            let mut settings = kept.clone();
            if let Some((activity, on)) = activity {
                if on && !settings.is_on(activity) && !settings.holds_more() {
                    return Err(ActivitySettingsError::TooMany);
                }
                settings = settings.turned(activity, on);
            }
            if let Some(language) = &language {
                settings.language = Some(language.clone());
            }
            Ok(settings)
        };
        let not_saved = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "the activity setting was not kept");
            ActivitySettingsError::NotSaved
        };
        let sink = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|active| active.sink.clone());
        // What is kept is read, changed, saved and put in force under one
        // lock, so two changes at once both count: a change of language
        // never brings back an activity the member is turning off.
        if let Some(sink) = sink {
            let mut stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return Err(ActivitySettingsError::NoWorkspace);
            }
            let settings = changed(&stored.activity)?;
            let before = std::mem::replace(&mut stored.activity, settings.clone());
            if let Err(error) = self.services.vault.save(&stored).await {
                stored.activity = before;
                return Err(not_saved(&error));
            }
            self.local.activity().set_settings(settings);
        } else {
            let open = self.local_open.lock().await;
            let Some((id, _)) = open.as_ref() else {
                return Err(ActivitySettingsError::NoWorkspace);
            };
            let mut workspaces = self
                .read_local_list()
                .await
                .map_err(|error| not_saved(&error))?;
            let entry = workspaces
                .iter_mut()
                .find(|local| local.id == *id)
                .ok_or(ActivitySettingsError::NoWorkspace)?;
            let settings = changed(&entry.activity.clone().unwrap_or_default())?;
            entry.activity = (!settings.is_default()).then(|| settings.clone());
            self.save_local_list(&workspaces)
                .await
                .map_err(|error| not_saved(&error))?;
            self.local.activity().set_settings(settings);
        }
        self.local.activity().forward().await;
        Ok(())
    }

    /// The app came in front of the member on an unlocked phone, as the
    /// activity's plugin says it. What a launch behind a locked phone
    /// could not open is tried again ([`Self::arrival_foreground`]); then,
    /// with no workspace open nothing is shown, and with one, what is
    /// shown is read again and handed to the phone again: only now can it
    /// start an activity, or start again one it ended at its own limit.
    pub async fn activity_foreground(self: &Arc<Self>) {
        self.arrival_foreground().await;
        if self.phase() == Phase::SignedOut {
            self.local.activity().settle();
        }
        self.local.activity().forward().await;
    }

    /// The reminders the member turned on for this device.
    pub fn reminder_settings(&self) -> ReminderSettings {
        self.local.reminders().settings()
    }

    /// Changes the member's reminders on this device and keeps them with
    /// the stored session or the local workspace's entry, never in the
    /// workspace. What is turned off is cleared from the phone at once,
    /// whatever can be read.
    ///
    /// `change` is given the settings as they are kept, and what it answers
    /// is saved and put in force under the same lock: two changes at once
    /// both count, so one of the language never brings back a reminder the
    /// member is turning off. An error it answers changes nothing.
    pub async fn change_reminder_settings(
        &self,
        change: impl FnOnce(&ReminderSettings) -> Result<ReminderSettings, ReminderSettingsError> + Send,
    ) -> Result<(), ReminderSettingsError> {
        let not_saved = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "the reminder setting was not kept");
            ReminderSettingsError::NotSaved
        };
        let sink = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|active| active.sink.clone());
        if let Some(sink) = sink {
            let mut stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return Err(ReminderSettingsError::NoWorkspace);
            }
            let settings = change(&stored.reminders)?;
            let before = std::mem::replace(&mut stored.reminders, settings.clone());
            if let Err(error) = self.services.vault.save(&stored).await {
                stored.reminders = before;
                return Err(not_saved(&error));
            }
            self.local.reminders().set_settings(settings);
        } else {
            let open = self.local_open.lock().await;
            let Some((id, _)) = open.as_ref() else {
                return Err(ReminderSettingsError::NoWorkspace);
            };
            let mut workspaces = self
                .read_local_list()
                .await
                .map_err(|error| not_saved(&error))?;
            let entry = workspaces
                .iter_mut()
                .find(|local| local.id == *id)
                .ok_or(ReminderSettingsError::NoWorkspace)?;
            let settings = change(&entry.reminders.clone().unwrap_or_default())?;
            entry.reminders = (!settings.is_default()).then(|| settings.clone());
            self.save_local_list(&workspaces)
                .await
                .map_err(|error| not_saved(&error))?;
            self.local.reminders().set_settings(settings);
        }
        self.local.reminders().forward().await;
        Ok(())
    }

    /// Keeps the member's yes, or no, that this phone sends where it is to
    /// its maps for each way they ask for, with the stored session or the
    /// local workspace's entry, never in the workspace. A no counts at once,
    /// also when it could not be kept.
    pub async fn allow_ways(&self, allowed: bool) -> Result<(), MapError> {
        let kept = self.keep_ways(allowed).await;
        // After the no counts: nothing is worked out on the old yes.
        if !allowed {
            self.local.activity().forget_arrivals().await;
        }
        kept
    }

    async fn keep_ways(&self, allowed: bool) -> Result<(), MapError> {
        let not_saved = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "the choice about ways was not kept");
            MapError::NotSaved
        };
        let maps = self.local.maps();
        let sink = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|active| active.sink.clone());
        if let Some(sink) = sink {
            let mut stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return Err(MapError::NoWorkspace);
            }
            if !allowed {
                maps.set_ways_allowed(false);
            }
            let before = std::mem::replace(&mut stored.ways_from_here, allowed);
            if let Err(error) = self.services.vault.save(&stored).await {
                stored.ways_from_here = before;
                return Err(not_saved(&error));
            }
            maps.set_ways_allowed(allowed);
        } else {
            let open = self.local_open.lock().await;
            let Some((id, _)) = open.as_ref() else {
                return Err(MapError::NoWorkspace);
            };
            if !allowed {
                maps.set_ways_allowed(false);
            }
            let mut workspaces = self
                .read_local_list()
                .await
                .map_err(|error| not_saved(&error))?;
            let entry = workspaces
                .iter_mut()
                .find(|local| local.id == *id)
                .ok_or(MapError::NoWorkspace)?;
            entry.ways_from_here = allowed;
            self.save_local_list(&workspaces)
                .await
                .map_err(|error| not_saved(&error))?;
            maps.set_ways_allowed(allowed);
        }
        Ok(())
    }

    /// The app came in front of the member on an unlocked phone, for the
    /// reminders: what a launch behind a locked phone could not open is
    /// tried again ([`Self::arrival_foreground`]); then, with no workspace
    /// open the phone holds no notice, and with one, what it holds is read
    /// again and handed to it again.
    pub async fn reminders_foreground(self: &Arc<Self>) {
        self.arrival_foreground().await;
        if self.phase() == Phase::SignedOut {
            self.local.reminders().settle();
        }
        self.local.reminders().forward().await;
    }

    /// Waits until the phone holds the notices a background wake left,
    /// read again now, up to `within`. The app is stopped once it tells
    /// the platform the wake is done, and what it had not handed over by
    /// then would be shown untrue (ADR 0054 §3).
    pub async fn reminders_handed(&self, within: Duration) {
        let reminders = self.local.reminders();
        let _ = tokio::time::timeout(within, async {
            reminders.refresh().await;
            reminders.handed(within).await;
        })
        .await;
    }

    /// The member's assistant settings on this device (ADR 0034 §4).
    pub fn assistant_settings(&self) -> DeviceAssistantSettings {
        self.local.assistant().device_settings()
    }

    /// Changes the member's assistant settings on this device and keeps
    /// them with the stored session. Turning indexing off removes the
    /// workspace's OS index entries through the index stream.
    pub async fn set_assistant_settings(
        &self,
        settings: DeviceAssistantSettings,
    ) -> Result<(), String> {
        let sink = self
            .active
            .lock()
            .await
            .as_ref()
            .map(|active| active.sink.clone());
        if let Some(sink) = sink {
            let mut stored = sink.stored.lock().await;
            if !sink.closed.load(Ordering::SeqCst) {
                stored.assistant = settings;
                self.services
                    .vault
                    .save(&stored)
                    .await
                    .map_err(|error| error.to_string())?;
            }
        }
        self.local.assistant().set_device_settings(settings);
        Ok(())
    }

    /// Closes the open workspace at once and holds the app in
    /// [`Phase::SigningOut`] while its storage is deleted.
    fn closing(&self) {
        // Assistant calls answer `assistant.signed_out` from now on.
        self.local.assistant().closing();
        if let Ok(mut slot) = self.bridge.write() {
            *slot = None;
        }
        self.local.routes().clear();
        if let Ok(mut sync) = self.sync.write() {
            *sync = None;
        }
        if let Ok(mut prepared) = self.prepared.lock() {
            *prepared = None;
        }
        self.update(|status| {
            *status = Status {
                phase: Phase::SigningOut,
                workspace: status.workspace.take(),
                ..Status::default()
            }
        });
    }

    fn signed_out(&self, notice: Option<String>) {
        self.set_bridge(None);
        self.local.routes().clear();
        if let Ok(mut sync) = self.sync.write() {
            *sync = None;
        }
        self.update(|status| {
            *status = Status {
                notice,
                ..Status::default()
            }
        });
    }

    /// The bridge over the open workspace, if one is open.
    pub fn bridge(&self) -> Option<Bridge> {
        self.bridge.read().ok().and_then(|bridge| bridge.clone())
    }

    /// The open workspace's settings, read as its member as the bridge's
    /// `GET .../objects/workspace-settings` would (any member reads them);
    /// `None` when no workspace is open or the engine cannot answer. The
    /// shell reads whether address lookup is on from them (ADR 0046 §4.3).
    pub async fn workspace_settings(&self) -> Option<platform_objects::WorkspaceSettings> {
        let bridge = self.bridge()?;
        match bridge.host().engine().workspace_settings().await {
            Ok(settings) => Some(settings),
            Err(error) => {
                tracing::warn!(%error, "workspace settings unavailable");
                None
            }
        }
    }

    /// The platform says whether the network is metered: mobile data or a
    /// personal hotspot. Desktops never say so.
    pub fn set_network(&self, metered: bool) {
        self.metered.store(metered, Ordering::SeqCst);
        self.reopen_sync_gate();
    }

    /// The member's preference, from the platform's settings: sync on
    /// mobile data too, or wait for another network.
    pub fn set_sync_on_mobile_data(&self, allowed: bool) {
        self.sync_on_mobile_data.store(allowed, Ordering::SeqCst);
        self.reopen_sync_gate();
    }

    /// The platform says whether the device is charging. Devices that
    /// never say count as charging.
    pub fn set_power(&self, charging: bool) {
        self.charging.store(charging, Ordering::SeqCst);
        self.reopen_sync_gate();
    }

    /// The member's preference, from the platform's settings: sync only
    /// while the device is charging.
    pub fn set_sync_only_while_charging(&self, only: bool) {
        self.sync_only_while_charging.store(only, Ordering::SeqCst);
        self.reopen_sync_gate();
    }

    /// Whether syncing may use the network now.
    pub fn sync_allowed(&self) -> bool {
        *self.sync_gate.borrow()
    }

    /// What syncing waits for now, if anything.
    fn sync_hold(&self) -> Option<SyncHold> {
        if self.metered.load(Ordering::SeqCst) && !self.sync_on_mobile_data.load(Ordering::SeqCst) {
            Some(SyncHold::MobileData)
        } else if self.sync_only_while_charging.load(Ordering::SeqCst)
            && !self.charging.load(Ordering::SeqCst)
        {
            Some(SyncHold::Power)
        } else {
            None
        }
    }

    fn reopen_sync_gate(&self) {
        let allowed = self.sync_hold().is_none();
        self.sync_gate.send_if_modified(|open| {
            let changed = *open != allowed;
            *open = allowed;
            changed
        });
    }

    /// The shell calls this after each write through the bridge, so the
    /// foreground loop pushes it, and an open local workspace's next
    /// automatic backup knows it changed.
    pub fn local_change(&self) {
        if self.phase() == Phase::Local {
            self.changed_since_backup.store(true, Ordering::SeqCst);
        }
        // A record done, cancelled or moved changes what is watched.
        self.local.arrival().ask();
        // A record started or done changes what the lock screen shows.
        self.local.activity().ask();
        // One made, moved or cancelled changes what is reminded of.
        self.local.reminders().ask();
        // One deleted or given another address moves on the map.
        self.local.maps().ask();
        // One finished or moved, or lookup turned off, leaves nothing that
        // was looked up for it.
        self.local.positions().ask_sweep();
        if let Some(sync) = self.sync.read().ok().and_then(|sync| sync.clone()) {
            sync.local_change();
        }
    }

    /// What the shell shows, with the lease read from the replica.
    pub async fn status(&self) -> Status {
        let mut status = self
            .status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default();
        status.sync_held_for = if matches!(status.phase, Phase::Syncing | Phase::Ready) {
            self.sync_hold()
        } else {
            None
        };
        status.sync_held = status.sync_held_for.is_some();
        if status.phase == Phase::Ready {
            let engine = self
                .active
                .lock()
                .await
                .as_ref()
                .map(|active| active.engine.clone());
            if let Some(engine) = engine {
                status.lease = engine.lease().await.ok().map(|lease| LeaseStatus {
                    expires_at: lease.expires_at,
                    locked: lease.locked,
                });
            }
        }
        status
    }

    /// At launch: reopens the workspace the keychain holds a session for,
    /// before any network, and starts following it.
    pub async fn resume(self: &Arc<Self>) {
        // Held throughout, so a local workspace cannot open while the
        // synced one is being reopened.
        let local = self.local_open.lock().await;
        match self.read_local_list().await {
            Ok(workspaces) => {
                // What a wipe that was cut short left. Never without the
                // list: a workspace it could not name would lose its files.
                let known: Vec<Uuid> = workspaces.iter().map(|local| local.id).collect();
                self.local_files.files().remove_abandoned(&known).await;
                self.finish_starting(&known).await;
            }
            Err(error) => {
                tracing::warn!(%error, "the list of local workspaces could not be read");
            }
        }
        if local.is_some() || self.phase() != Phase::SignedOut {
            return;
        }
        // Read once: a wipe left unfinished is finished before the session
        // it belongs to is used. Without a session to go by, nothing opens
        // and the marks stay for the next launch.
        let stored = self.services.vault.load().await;
        if let Ok(stored) = &stored {
            if self.finish_wiping(stored.as_ref()).await {
                return;
            }
        }
        match stored {
            Ok(Some(stored)) => {
                let files = device_databases(&self.directory, self.services.keys.clone());
                if let Err(notice) = self.activate(stored, files, None).await {
                    self.signed_out(Some(notice));
                }
            }
            Ok(None) => {}
            Err(error) => self.signed_out(Some(format!(
                "The saved sign-in could not be read: {error}. Sign in again."
            ))),
        }
    }

    /// Clears what was made of local workspaces the app ended before it had
    /// listed. The list is at hand, so a workspace in it only loses its mark.
    async fn finish_starting(&self, listed: &[Uuid]) {
        for id in self.starting.all() {
            if listed.contains(&id) {
                let _ = self.starting.end(id);
            } else {
                self.abandon_start(id).await;
            }
        }
    }

    /// Deletes what was made of a local workspace that is not listed. What
    /// cannot be deleted keeps its mark, for the next launch.
    async fn abandon_start(&self, id: Uuid) {
        let ended = match self.local_files.wipe(id).await {
            Ok(()) => self.starting.end(id).map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = ended {
            tracing::warn!(%error, "an unfinished local workspace could not be cleared");
        }
    }

    /// Marks the local workspace `id` as being started and makes its key.
    async fn start_local(&self, id: Uuid) -> Result<(), LocalError> {
        let storage = |error: String| LocalError::Storage(error);
        self.starting
            .begin(id)
            .map_err(|error| storage(error.to_string()))?;
        // An opening left over from deleting this workspace must not destroy
        // the key made here.
        self.local_files.starting(id).await;
        if let Err(error) = self.services.local_keys.create(id).await {
            // Not cleared here: the key that is there may be in use.
            let _ = self.starting.end(id);
            return Err(storage(error.to_string()));
        }
        Ok(())
    }

    /// What the device has of a workspace that is neither listed nor the
    /// replica. Only [`Leftover::Nothing`] may be cleared: no database, one
    /// without a table, one without the key anybody could read it with, or
    /// one a mark says was never listed. Anything else may be the only copy
    /// of a workspace the list has lost.
    async fn leftover(&self, id: Uuid) -> Result<Leftover, LocalError> {
        let storage = |error: String| LocalError::Storage(error);
        let marked = self
            .starting
            .holds(id)
            .map_err(|error| storage(error.to_string()))?;
        if marked || self.local_files.holds_nothing(id) {
            return Ok(Leftover::Nothing);
        }
        let key = self.services.local_keys.existing(id).await;
        if key.map_err(|error| storage(error.to_string()))?.is_none() {
            return Ok(Leftover::Nothing);
        }
        match self.local_files.holds_tables(id).await {
            Ok(false) => Ok(Leftover::Nothing),
            Ok(true) => Ok(Leftover::Workspace),
            Err(error @ SqliteStoreError::Suspended) => Err(storage(error.to_string())),
            Err(_) => Ok(Leftover::Unreadable),
        }
    }

    /// Finishes the wipes the app ended in the middle of, before anything
    /// opens the workspace again. Answers whether the stored session was
    /// one of theirs.
    async fn finish_wiping(&self, session: Option<&StoredSession>) -> bool {
        let mut signed_out = false;
        for id in self.wiping.all() {
            let files = device_databases(&self.directory, self.services.keys.clone());
            let theirs = session.filter(|stored| stored.profile.workspace.id == id);
            let deleted = self.delete_replica(&files, id, theirs.is_some()).await;
            if let Some(stored) = theirs {
                // Nobody knows any more whether the server heard of it.
                let copy = if deleted { COPY_DELETED } else { COPY_KEPT };
                let shared = stored.energy.on || stored.energy.deletion_pending;
                self.signed_out(Some(format!(
                    "This device was signed out. {copy}. The server may not know, so revoke the device in Settings → Devices on the web if it is still listed there.{}",
                    if shared { DAYS_STAY } else { "" }
                )));
                signed_out = true;
            }
        }
        signed_out
    }

    /// Marks the replica `id` as being deleted. Without the mark (the
    /// storage is full, say) the caller deletes the session first.
    fn mark_wiping(&self, id: Uuid) -> bool {
        match self.wiping.begin(id) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "a wipe could not be marked as begun");
                false
            }
        }
    }

    async fn delete_session(&self) -> bool {
        match self.services.vault.delete().await {
            Ok(()) => true,
            Err(error) => {
                tracing::error!(%error, "the stored session could not be deleted");
                false
            }
        }
    }

    /// The first thing a sign-out or a wipe does with the workspace it took
    /// from `active`: what follows waits for work under way and for the
    /// server, and the app may end meanwhile. From here on the next launch
    /// finishes it, or finds no session to open the workspace with.
    async fn begin_forgetting(&self, active: &Active) {
        if !self.mark_wiping(active.workspace) {
            let _stored = active.sink.stored.lock().await;
            active.sink.closed.store(true, Ordering::SeqCst);
            self.delete_session().await;
        }
    }

    /// Deletes a server workspace's files and key, and the stored session if
    /// it is the workspace's. Marked until all of it is gone, so the next
    /// launch goes on with whatever is left; where it cannot be marked, the
    /// session goes first, so that launch opens nothing. Answers whether the
    /// files are gone.
    async fn delete_replica(&self, files: &SqliteTenantDatabases, id: Uuid, session: bool) -> bool {
        let marked = self.mark_wiping(id);
        let mut forgotten = !session;
        if !marked && !forgotten {
            forgotten = self.delete_session().await;
        }
        let wiped = files.wipe(id).await.is_ok();
        if !wiped {
            tracing::error!("the workspace files could not be deleted");
        }
        if !forgotten {
            forgotten = self.delete_session().await;
        }
        if wiped && forgotten {
            if let Err(error) = self.wiping.end(id) {
                tracing::warn!(%error, "a finished wipe is still marked");
            }
        } else if !marked {
            // The files that did go may have made room for it.
            self.mark_wiping(id);
        }
        wiped
    }

    /// Clears what is left of the workspace `id`, and starts it empty, before
    /// a sign-in to it is stored (ADR 0029 §4). An
    /// unfinished wipe is finished here, with the session it was for, so its
    /// mark never meets the new one.
    async fn clear_for_sign_in(
        &self,
        files: &SqliteTenantDatabases,
        id: Uuid,
    ) -> Result<(), String> {
        files.wipe(id).await.map_err(|error| error.to_string())?;
        if self.wiping.holds(id).map_err(|error| error.to_string())? {
            let vault = &self.services.vault;
            vault.delete().await.map_err(|error| error.to_string())?;
            self.wiping.end(id).map_err(|error| error.to_string())?;
        }
        // Said outright: databases never bring back a workspace they wiped.
        files.create(id).await.map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Starts signing in to the workspace at `address` in the system
    /// browser. [`Controller::status`] follows it.
    pub fn start_sign_in(self: &Arc<Self>, address: &str) -> Result<(), SignInError> {
        let (server, workspace) = parse_address(address)?;
        if self.is_local(workspace) {
            return Err(SignInError::LocalWorkspace);
        }
        // Not while a local workspace is being created, opened or deleted.
        let local = self.local_open.try_lock().map_err(|_| SignInError::Busy)?;
        if local.is_some() {
            return Err(SignInError::Busy);
        }
        let mut attempt = self.attempt.lock().map_err(|_| SignInError::Busy)?;
        {
            let mut status = self.status.lock().map_err(|_| SignInError::Busy)?;
            if status.phase != Phase::SignedOut {
                return Err(SignInError::Busy);
            }
            *status = Status {
                phase: Phase::Browser,
                server: Some(server.clone()),
                ..Status::default()
            };
        }
        let number = self.sign_in_attempt.fetch_add(1, Ordering::SeqCst) + 1;
        let controller = self.clone();
        *attempt = Some(tokio::spawn(async move {
            if let Err(notice) = controller.sign_in(server, workspace).await {
                controller.sign_in_failed(number, notice).await;
            }
        }));
        Ok(())
    }

    /// Back to the sign-in screen with `notice`, only if attempt `number`
    /// is still the one under way: cancelling one does not always stop it
    /// at once, and what the member did since must stand. The local lock is
    /// held from the check to the reset, so no local workspace opens in
    /// between.
    async fn sign_in_failed(&self, number: u64, notice: String) {
        let _local = self.local_open.lock().await;
        if self.sign_in_attempt.load(Ordering::SeqCst) == number
            && matches!(self.phase(), Phase::Browser | Phase::Syncing)
        {
            self.signed_out(Some(notice));
        }
    }

    /// Stops a sign-in that is waiting for the browser.
    pub fn cancel_sign_in(&self) {
        if !matches!(self.phase(), Phase::Browser) {
            return;
        }
        self.sign_in_attempt.fetch_add(1, Ordering::SeqCst);
        if let Some(attempt) = self
            .attempt
            .lock()
            .ok()
            .and_then(|mut attempt| attempt.take())
        {
            attempt.abort();
        }
        self.signed_out(None);
    }

    async fn sign_in(self: &Arc<Self>, server: String, workspace: Uuid) -> Result<(), String> {
        let sign_in =
            SignIn::start(&server, &self.settings.redirect_uri).map_err(|error| message(&error))?;
        let pending = self
            .services
            .redirects
            .prepare()
            .await
            .map_err(|error| format!("The app could not receive the sign-in ({error})."))?;
        self.services
            .browser
            .open(&sign_in.browser_url())
            .map_err(|error| format!("The browser could not be opened ({error})."))?;
        let redirect = tokio::time::timeout(SIGN_IN_WAIT, pending)
            .await
            .map_err(|_| "The sign-in timed out. Try again.".to_owned())?
            .map_err(|error| format!("The sign-in did not come back ({error})."))?;
        let code = sign_in.code(&redirect).map_err(|error| message(&error))?;
        let client = TokenClient::new(&server).map_err(|error| message(&error))?;
        let tokens = client
            .redeem(
                &sign_in,
                &code,
                &Registration {
                    workspace,
                    device_name: self.settings.device_name.clone(),
                    platform: self.settings.platform.clone(),
                },
            )
            .await
            .map_err(|error| message(&error))?;
        self.update(|status| status.phase = Phase::Syncing);
        let profile = client
            .profile(&tokens.access_token, workspace)
            .await
            .map_err(|error| message(&error))?;
        // The list read again, in case it changed while the browser was
        // open: a server never gets a local workspace's id.
        let refused = match self.services.local_workspaces.load().await {
            Ok(locals) => locals
                .iter()
                .any(|local| local.id == workspace || local.id == profile.workspace.id)
                .then(|| SignInError::LocalWorkspace.to_string()),
            Err(error) => Some(format!("The device's storage is unavailable ({error}).")),
        };
        if let Some(notice) = refused {
            // Nothing is kept, so the server forgets the device too.
            let _ = client.sign_out(&tokens.access_token, workspace).await;
            return Err(notice);
        }
        let stored = StoredSession {
            server: server.clone(),
            refresh_token: tokens.refresh_token.clone(),
            offline_limit_seconds: tokens.offline_limit_seconds,
            profile,
            assistant: DeviceAssistantSettings::default(),
            energy: EnergySharing::default(),
            arrival: ArrivalSettings::default(),
            activity: ActivitySettings::default(),
            reminders: ReminderSettings::default(),
            ways_from_here: false,
        };
        // Before the sign-in is stored: ended in between, the app must not
        // open the workspace over an older replica, or take the new session
        // for that of an unfinished wipe.
        let files = device_databases(&self.directory, self.services.keys.clone());
        let id = stored.profile.workspace.id;
        if let Err(error) = self.clear_for_sign_in(&files, id).await {
            tracing::error!(%error, "an older replica could not be cleared");
            let _ = client.sign_out(&tokens.access_token, workspace).await;
            return Err("The device's storage is unavailable.".to_owned());
        }
        if let Err(error) = self.services.vault.save(&stored).await {
            // A device the app cannot keep a token for is signed out again.
            let _ = files.wipe(id).await;
            let _ = client.sign_out(&tokens.access_token, workspace).await;
            return Err(format!("The sign-in could not be saved: {error}."));
        }
        self.activate(stored, files, Some(tokens)).await
    }

    /// Builds the replica's engine and bridge for the stored member and
    /// starts the sync loop. A resumed workspace opens at once; a new one
    /// opens after its first sync.
    async fn activate(
        self: &Arc<Self>,
        stored: StoredSession,
        files: Arc<SqliteTenantDatabases>,
        tokens: Option<Tokens>,
    ) -> Result<(), String> {
        let profile = stored.profile.clone();
        let workspace = profile.workspace.id;
        self.local.assistant().set_device_settings(stored.assistant);
        self.local.arrival().set_settings(stored.arrival.clone());
        self.local.activity().set_settings(stored.activity.clone());
        self.local
            .reminders()
            .set_settings(stored.reminders.clone());
        self.local.maps().set_ways_allowed(stored.ways_from_here);
        self.energy_reset(stored.energy.on || stored.energy.deletion_pending);
        self.local.positions().kept_in(workspace, files.clone());
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
        // Reports nothing until the workspace opens below.
        let tap = self.local.feed().tap(workspace);
        let engine = replica_engine(store.clone(), &profile, &tap);
        engine
            .set_offline_limit(stored.offline_limit_seconds)
            .await
            .map_err(|_| "The device's copy of the workspace could not be opened.".to_owned())?;
        // The labels this app carries for the first-party plugins, so they
        // are in the member's language offline. Without them the server's
        // own are shown.
        if let Err(error) = engine
            .put_carried_translations(&crate::plugins::bundled_manifests())
            .await
        {
            tracing::warn!(error = %error, "carried translations not taken");
        }
        let client = TokenClient::new(&stored.server).map_err(|error| message(&error))?;
        let sink = Arc::new(Sink {
            vault: self.services.vault.clone(),
            engine: engine.clone(),
            stored: tokio::sync::Mutex::new(stored.clone()),
            closed: std::sync::atomic::AtomicBool::new(false),
            profile: tokio::sync::Mutex::new(()),
            handoff: std::sync::OnceLock::new(),
            profile_unsaved: std::sync::atomic::AtomicBool::new(false),
        });
        let session = Arc::new(match &tokens {
            Some(tokens) => DeviceSession::new(client, tokens, sink.clone()),
            None => DeviceSession::resume(
                client,
                workspace,
                stored.refresh_token.clone(),
                sink.clone(),
            ),
        });
        let transport = HttpTransport::new(stored.server.clone(), workspace, session.clone())
            .map_err(|error| error.to_string())?;
        let members = Arc::new(ProfileRefresh {
            controller: Arc::downgrade(self),
            generation: std::sync::OnceLock::new(),
            session: session.clone(),
            sink: sink.clone(),
            store: store.clone(),
            tap: tap.clone(),
        });
        let mut sync =
            SyncClient::new(engine.clone(), transport).with_member_refresh(members.clone());
        // A profile reread hands the loop the member's engine from here on.
        let _ = sink.handoff.set(sync.handoff());
        if let Some(marks) = self.marks.get() {
            sync = sync.with_marks(Arc::new(crate::marks::SyncMarks(marks.clone())));
        }
        let sync = Arc::new(sync);
        let bridge = bridge_for(engine.clone(), &profile, &tap, &self.local);
        if let Ok(mut prepared) = self.prepared.lock() {
            *prepared = Some(bridge.clone());
        }
        let resumed = tokens.is_none();
        self.update(|status| {
            *status = Status {
                phase: if resumed {
                    Phase::Ready
                } else {
                    Phase::Syncing
                },
                server: Some(stored.server.clone()),
                workspace: Some(profile.workspace.name.clone()),
                member: Some(profile.member.display_name.clone()),
                ..Status::default()
            }
        });
        if let Ok(mut slot) = self.sync.write() {
            *slot = Some(sync.clone());
        }
        if resumed {
            self.set_bridge(Some(bridge.clone()));
        }
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = members.generation.set(generation);
        let (stop, stopped) = watch::channel(false);
        let mut active = self.active.lock().await;
        self.local.feed().activate(&tap);
        if let Err(error) = tap.start(&engine).await {
            // The first write or sync step reads the change log again.
            tracing::warn!(%error, "the change feed could not read the replica");
        }
        let reads = LocalWrites::default();
        let reader_task = tokio::spawn(read_local_writes(
            tap.clone(),
            engine.clone(),
            reads.clone(),
            stopped.clone(),
        ));
        let task = tokio::spawn(self.clone().run_sync(
            generation,
            sync,
            session.clone(),
            reads.clone(),
            stopped.clone(),
        ));
        let profile_task = tokio::spawn(self.clone().watch_profile(
            generation,
            session.clone(),
            sink.clone(),
            store,
            tap.clone(),
            stopped.clone(),
        ));
        let lease_task = tokio::spawn(watch_lease(
            tap.clone(),
            engine.clone(),
            self.local.arrival().clone(),
            self.local.activity().clone(),
            self.local.reminders().clone(),
            self.local.maps().clone(),
            stopped,
        ));
        *active = Some(Active {
            generation,
            workspace,
            files,
            engine,
            session,
            sink,
            tap,
            stop,
            task: Some(task),
            lease_task: Some(lease_task),
            reads,
            reader_task: Some(reader_task),
            profile_task: Some(profile_task),
            wakes: Vec::new(),
        });
        drop(active);
        // A device signed in again is a new device to the server: it gets
        // the platform's token too. A failure leaves the app working; the
        // next launch or token tries again.
        let controller = self.clone();
        tokio::spawn(async move {
            let _ = controller.send_push().await;
        });
        Ok(())
    }

    /// Follows the workspace until stopped, retrying while offline.
    async fn run_sync(
        self: Arc<Self>,
        generation: u64,
        sync: Arc<SyncClient<HttpTransport>>,
        session: Arc<DeviceSession>,
        reads: LocalWrites,
        mut stopped: watch::Receiver<bool>,
    ) {
        let mut delay = RETRY_MIN;
        let mut checked: Option<tokio::time::Instant> = None;
        loop {
            if *stopped.borrow() {
                return;
            }
            // Held by the member's settings (mobile data, or not
            // charging): wait, then sync what changed meanwhile.
            let mut gate = self.sync_gate.subscribe();
            if !*gate.borrow_and_update() {
                loop {
                    // Meanwhile a token refresh, small, every so often: a
                    // device revoked while it waits is still wiped.
                    if checked.is_none_or(|at| at.elapsed() >= HELD_CHECK_EVERY) {
                        checked = Some(tokio::time::Instant::now());
                        if let Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)) =
                            session.refresh().await
                        {
                            self.wipe(generation).await;
                            return;
                        }
                    }
                    tokio::select! {
                        _ = stopped.wait_for(|stop| *stop) => return,
                        _ = gate.wait_for(|open| *open) => break,
                        () = tokio::time::sleep(HELD_CHECK_EVERY) => {}
                    }
                }
                sync.reconnected();
                continue;
            }
            let mut stop = stopped.clone();
            let until_stopped = async move {
                // Stopped, or held until the network changes.
                tokio::select! {
                    _ = stop.wait_for(|stop| *stop) => {}
                    _ = gate.wait_for(|open| !*open) => {}
                }
            };
            let observer = self.clone();
            let reads = reads.clone();
            let observe = move |report: &SyncReport| {
                observer.synced(generation, report);
                // Battery summaries go after a foreground sync, when due.
                observer.share_energy_when_due();
                // Settled conflicts and held-back edits are the member's
                // own changes, in the change log.
                reads.ask();
            };
            let result = sync
                .follow(MutationContext::new(Uuid::now_v7()), until_stopped, observe)
                .await;
            let failure = match result {
                // Stopped, or held: the loop's top tells which.
                Ok(()) => continue,
                Err(SyncError::WipeRequired) => {
                    self.wipe(generation).await;
                    return;
                }
                Err(SyncError::Unauthorized) => match session.refresh().await {
                    Ok(_) => continue,
                    Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)) => {
                        self.wipe(generation).await;
                        return;
                    }
                    Err(error) => error.to_string(),
                },
                Err(error) => error.to_string(),
            };
            if self.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            self.update(|status| status.sync_error = Some(failure));
            tokio::select! {
                _ = stopped.wait_for(|stop| *stop) => return,
                () = tokio::time::sleep(delay) => {}
            }
            delay = (delay * 2).min(RETRY_MAX);
            // Back online: the next sync also asks which records the
            // member lost access to meanwhile.
            sync.reconnected();
        }
    }

    fn synced(&self, generation: u64, _report: &SyncReport) {
        if self.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        // What a sync brought may have started or ended what the lock
        // screen shows (ADR 0054 §4).
        self.local.activity().ask();
        // Nor is what is reminded of the same (ADR 0054 §5), and the lease
        // lasts longer.
        self.local.reminders().ask();
        // A record may have left the member's sight, or moved.
        self.local.maps().ask();
        self.local.positions().ask_sweep();
        let mut open = false;
        self.update(|status| {
            status.last_synced_at = Some(Utc::now());
            status.sync_error = None;
            if status.phase == Phase::Syncing {
                status.phase = Phase::Ready;
                open = true;
            }
        });
        if open {
            let bridge = self
                .prepared
                .lock()
                .ok()
                .and_then(|prepared| prepared.clone());
            self.set_bridge(bridge);
        }
    }

    /// Rereads the member's profile at start and every [`PROFILE_EVERY`],
    /// so permissions and roles an administrator changes reach the
    /// replica's engine without another sign-in. Offline, the stored
    /// profile stays in force.
    async fn watch_profile(
        self: Arc<Self>,
        generation: u64,
        session: Arc<DeviceSession>,
        sink: Arc<Sink>,
        store: Arc<dyn ObjectStore>,
        tap: FeedTap,
        mut stopped: watch::Receiver<bool>,
    ) {
        loop {
            if *stopped.borrow() {
                return;
            }
            // Small, so it runs even while syncing waits for another
            // network: lost permissions apply without waiting for Wi-Fi.
            // Offline, the stored profile stays in force.
            let _ = self
                .reread_profile(generation, &session, &sink, &store, &tap)
                .await;
            tokio::select! {
                _ = stopped.wait_for(|stop| *stop) => return,
                () = tokio::time::sleep(PROFILE_EVERY) => {}
            }
        }
    }

    /// Rereads the member's profile now, as when the app returns to the
    /// foreground, and applies a change to the replica's engine.
    pub async fn refresh_profile(&self) -> Result<(), String> {
        let (generation, session, sink, files, tap) = {
            let active = self.active.lock().await;
            let Some(active) = active.as_ref() else {
                return Ok(());
            };
            (
                active.generation,
                active.session.clone(),
                active.sink.clone(),
                active.files.clone(),
                active.tap.clone(),
            )
        };
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files));
        self.reread_profile(generation, &session, &sink, &store, &tap)
            .await
            .map_err(|error| error.to_string())
    }

    /// Reads the member's profile from the server and applies it. One
    /// rereading at a time: the timer, the app coming to the foreground
    /// and the sync loop all come here, and the answer read last is the
    /// one applied last.
    async fn reread_profile(
        &self,
        generation: u64,
        session: &DeviceSession,
        sink: &Sink,
        store: &Arc<dyn ObjectStore>,
        tap: &FeedTap,
    ) -> Result<(), AuthError> {
        let _one_at_a_time = sink.profile.lock().await;
        let token = session.access().await?;
        let profile = session
            .client()
            .profile(&token, session.workspace())
            .await?;
        self.apply_profile(generation, sink, store, tap, profile)
            .await;
        Ok(())
    }

    /// Applies a profile the server answered. Everything that makes the
    /// app act as the member it describes happens before the first await:
    /// the engine handed to the sync loop, the bridge, and the profile kept
    /// to compare the next answer with. The caller may be dropped at any
    /// await (a wake's deadline drops the loop's request), and a profile
    /// kept without its engine and bridge would never be applied, since
    /// the next answer equals it. Only the save to the vault comes after,
    /// and one that did not finish is made by the next reread.
    async fn apply_profile(
        &self,
        generation: u64,
        sink: &Sink,
        store: &Arc<dyn ObjectStore>,
        tap: &FeedTap,
        profile: DeviceProfile,
    ) {
        let mut stored = sink.stored.lock().await;
        if sink.closed.load(Ordering::SeqCst)
            || self.generation.load(Ordering::SeqCst) != generation
        {
            return;
        }
        if stored.profile != profile {
            // The sync loop acts as the member too: when their permissions
            // or roles changed, it gets an engine for them. It takes it up
            // once the step in flight has finished, and then takes the
            // definitions again as that member (ADR 0024, "Access that
            // changes without a definition"). Whatever it pushes meanwhile
            // as the member they were, the server judges as the member
            // they are.
            let caller_changed = stored.profile.member.permissions != profile.member.permissions
                || stored.profile.member.role_ids != profile.member.role_ids;
            if caller_changed {
                if let Some(handoff) = sink.handoff.get() {
                    handoff.set(replica_engine(store.clone(), &profile, tap));
                }
            }
            let bridge = bridge_for(
                replica_engine(store.clone(), &profile, tap),
                &profile,
                tap,
                &self.local,
            );
            if let Ok(mut prepared) = self.prepared.lock() {
                *prepared = Some(bridge.clone());
            }
            let mut open = false;
            self.update(|status| {
                status.member = Some(profile.member.display_name.clone());
                status.workspace = Some(profile.workspace.name.clone());
                open = status.phase == Phase::Ready;
            });
            if open {
                self.set_bridge(Some(bridge));
            }
            sink.profile_unsaved.store(true, Ordering::SeqCst);
            stored.profile = profile;
        }
        if sink.profile_unsaved.load(Ordering::SeqCst) {
            match self.services.vault.save(&stored).await {
                Ok(()) => sink.profile_unsaved.store(false, Ordering::SeqCst),
                Err(error) => tracing::warn!(%error, "the refreshed profile was not stored"),
            }
        }
    }

    /// Refreshes the device's tokens now, as when the app comes back to
    /// the foreground. A server that refuses the device wipes it.
    /// Takes the token the platform's push service gave the app (ADR
    /// 0030): APNs on iOS, FCM on Android. It is kept for later workspaces
    /// and sent now if one is open. The platform may hand out a new token at
    /// any time; each one replaces the last.
    pub async fn register_push(&self, provider: PushProvider, token: &str) -> Result<(), String> {
        if token.is_empty() {
            return Err("the push token is empty".into());
        }
        if let Ok(mut push) = self.push.lock() {
            *push = Some((provider, token.to_owned()));
        }
        self.send_push().await
    }

    /// Sends the platform's push token for the open workspace, if both exist.
    async fn send_push(&self) -> Result<(), String> {
        let Some((provider, token)) = self.push.lock().ok().and_then(|push| push.clone()) else {
            return Ok(());
        };
        let (generation, workspace, session) = {
            let active = self.active.lock().await;
            let Some(active) = active.as_ref() else {
                return Ok(());
            };
            (active.generation, active.workspace, active.session.clone())
        };
        let result = match session.access().await {
            Ok(access) => {
                session
                    .client()
                    .set_push(&access, workspace, provider, &token)
                    .await
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => Ok(()),
            Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)) => {
                self.wipe(generation).await;
                Ok(())
            }
            Err(error) => Err(message(&error)),
        }
    }

    // --- Battery summaries shared with the workspace -------------------------

    /// Where the battery summaries come from, on a device that keeps them
    /// (on iOS, the MetricKit summaries). Set once, before
    /// [`Controller::resume`]; without it sharing is unavailable.
    pub fn set_energy_days(&self, days: Arc<dyn EnergyDays>) {
        let _ = self.energy_days.set(days);
    }

    fn energy_reset(&self, wanted: bool) {
        self.energy_wanted.store(wanted, Ordering::SeqCst);
        if let Ok(mut runtime) = self.energy_runtime.lock() {
            *runtime = EnergyRuntime::default();
        }
    }

    /// The open server workspace's stored session, once it is open.
    async fn open_sink(&self) -> Option<Arc<Sink>> {
        if self.phase() != Phase::Ready {
            return None;
        }
        self.active
            .lock()
            .await
            .as_ref()
            .map(|active| active.sink.clone())
    }

    /// Whether the open workspace's battery summaries are shared, for the
    /// app's screens. Unavailable without an open server workspace, or on
    /// a device that keeps no summaries.
    pub async fn energy_sharing(&self) -> EnergySharingStatus {
        let mut status = EnergySharingStatus::default();
        let Some(sink) = self.open_sink().await else {
            return status;
        };
        {
            let stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return status;
            }
            status.on = stored.energy.on;
            status.deletion_pending = stored.energy.deletion_pending;
            status.sent_days = stored.energy.sent.len();
        }
        status.available = self.energy_days.get().is_some();
        if let Ok(runtime) = self.energy_runtime.lock() {
            status.last_sent_at = runtime.last_sent_at;
            status.problem = runtime.problem.clone();
        }
        status
    }

    /// Turns sharing the battery summaries with the open workspace on or
    /// off, keeps the choice with the stored session, and answers with it
    /// at once. A change is acted on in a task of its own: on sends the
    /// days the server lacks; off stops sending at once and asks the
    /// server to delete what this device sent. Asking for the setting it
    /// already has starts nothing, except off with a deletion still
    /// pending, which asks for it again. Offline, the deletion stays
    /// pending, stored, and is asked again after later syncs until the
    /// server confirms it.
    pub async fn set_energy_sharing(
        self: &Arc<Self>,
        on: bool,
    ) -> Result<EnergySharingStatus, EnergySharingError> {
        if self.energy_days.get().is_none() {
            return Err(EnergySharingError::NotKept);
        }
        let Some(sink) = self.open_sink().await else {
            return Err(EnergySharingError::SignedOut);
        };
        let act = {
            let mut stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return Err(EnergySharingError::SignedOut);
            }
            let changed = stored.energy.on != on;
            if changed {
                let mut energy = stored.energy.clone();
                energy.on = on;
                if !on {
                    energy.sent.clear();
                    energy.deletion_pending = true;
                }
                let previous = std::mem::replace(&mut stored.energy, energy);
                if let Err(error) = self.services.vault.save(&stored).await {
                    tracing::warn!(%error, "the battery sharing setting was not stored");
                    stored.energy = previous;
                    return Err(EnergySharingError::Storage);
                }
            }
            self.energy_wanted.store(
                stored.energy.on || stored.energy.deletion_pending,
                Ordering::SeqCst,
            );
            changed || (!on && stored.energy.deletion_pending)
        };
        if act {
            self.spawn_energy(true);
        }
        Ok(self.energy_sharing().await)
    }

    /// Runs one share in a task of its own, counted until it ends: forced
    /// for a changed setting, or the round `share_energy_when_due` marked
    /// running, which it unmarks when done.
    fn spawn_energy(self: &Arc<Self>, force: bool) {
        self.energy_tasks.send_modify(|tasks| *tasks += 1);
        // Uncounted, and the round unmarked, however the share ends: done,
        // panicked or aborted.
        let task = EnergyTask {
            controller: self.clone(),
            round: !force,
        };
        let share = tokio::spawn(async move {
            task.controller.share_energy(force).await;
            drop(task);
        });
        if let Ok(mut shares) = self.energy_shares.lock() {
            shares.retain(|share| !share.is_finished());
            shares.push(share.abort_handle());
        }
    }

    /// Stops every share running in a task of its own: an upload under way
    /// is dropped, and with it `energy_lock`, as the task ends.
    fn stop_energy_shares(&self) {
        if let Ok(mut shares) = self.energy_shares.lock() {
            for share in shares.drain(..) {
                share.abort();
            }
        }
    }

    /// Waits until no share runs in a task of its own: for tests, which
    /// otherwise could not tell when one ends.
    #[doc(hidden)]
    pub async fn energy_settled(&self) {
        let mut tasks = self.energy_tasks.subscribe();
        let _ = tasks.wait_for(|tasks| *tasks == 0).await;
    }

    /// Shares the battery summaries, or sends a pending deletion, if the
    /// open workspace wants either and it is due: at most every six hours
    /// after one that worked, five minutes after one that failed. The
    /// foreground sync calls it after each sync, and the shell when the
    /// app comes back to the foreground; it runs in a task of its own and
    /// never more than one at a time. Nothing runs on a timer.
    pub fn share_energy_when_due(self: &Arc<Self>) {
        if !self.energy_wanted.load(Ordering::SeqCst)
            || self.energy_days.get().is_none()
            || !self.energy_due()
            || self.energy_running.swap(true, Ordering::SeqCst)
        {
            return;
        }
        self.spawn_energy(false);
    }

    fn energy_due(&self) -> bool {
        self.energy_runtime
            .lock()
            .map(|runtime| match runtime.attempted {
                None => true,
                Some((at, failed)) => {
                    at.elapsed() >= if failed { ENERGY_RETRY } else { ENERGY_EVERY }
                }
            })
            .unwrap_or(false)
    }

    /// One exchange with the server about the battery summaries, under
    /// `energy_lock`, so an upload is never overtaken by the deletion that
    /// follows it.
    async fn share_energy(&self, force: bool) {
        let Some(source) = self.energy_days.get().cloned() else {
            return;
        };
        if !force && !self.energy_due() {
            return;
        }
        let exchange = self.energy_lock.lock().await;
        let open = {
            let active = self.active.lock().await;
            active.as_ref().map(|active| {
                (
                    active.generation,
                    active.workspace,
                    active.session.clone(),
                    active.sink.clone(),
                )
            })
        };
        let Some((generation, workspace, session, sink)) = open else {
            return;
        };
        let outcome = self
            .exchange_energy(source, workspace, &session, &sink)
            .await;
        drop(exchange);
        let (problem, failed) = match outcome {
            EnergyOutcome::Done => (None, false),
            EnergyOutcome::Refused(code) => (Some(code), false),
            EnergyOutcome::Failed(code) => (Some(code), true),
            EnergyOutcome::Wipe => {
                self.wipe(generation).await;
                return;
            }
        };
        if self.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        if let Some(code) = &problem {
            tracing::info!(code = %code, "the battery summaries were not shared");
        }
        if let Ok(mut runtime) = self.energy_runtime.lock() {
            runtime.attempted = Some((tokio::time::Instant::now(), failed));
            runtime.problem = problem;
        }
    }

    async fn energy_on(sink: &Sink) -> bool {
        let stored = sink.stored.lock().await;
        stored.energy.on && !sink.closed.load(Ordering::SeqCst)
    }

    /// Keeps that the server stored `days`, unless sharing was turned off
    /// meanwhile.
    async fn energy_stored(&self, sink: &Sink, days: &[(platform_sync::EnergyDay, String)]) {
        let mut stored = sink.stored.lock().await;
        if !stored.energy.on || sink.closed.load(Ordering::SeqCst) {
            return;
        }
        let today = Utc::now().date_naive();
        for (day, digest) in days {
            stored.energy.sent.insert(day.day, digest.clone());
        }
        crate::energy_share::prune(&mut stored.energy.sent, today);
        if let Err(error) = self.services.vault.save(&stored).await {
            // Sent again next time: the server replaces a day.
            tracing::warn!(%error, "the battery days sent were not stored");
        }
        if let Ok(mut runtime) = self.energy_runtime.lock() {
            runtime.last_sent_at = Some(Utc::now());
        }
    }

    async fn exchange_energy(
        &self,
        source: Arc<dyn EnergyDays>,
        workspace: Uuid,
        session: &DeviceSession,
        sink: &Sink,
    ) -> EnergyOutcome {
        use platform_sync::EnergyError;
        let state = {
            let stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return EnergyOutcome::Done;
            }
            stored.energy.clone()
        };
        if !state.on && !state.deletion_pending {
            return EnergyOutcome::Done;
        }
        let _mark = self.mark(crate::marks::Action::EnergyShare);
        let failed = |error: EnergyError| match error {
            EnergyError::Auth(AuthError::WipeRequired) => EnergyOutcome::Wipe,
            other => EnergyOutcome::Failed(other.code().to_owned()),
        };
        let token = match session.access().await {
            Ok(token) => token,
            Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)) => {
                return EnergyOutcome::Wipe
            }
            Err(error) => return failed(EnergyError::Auth(error)),
        };
        let client = session.client();
        if state.deletion_pending {
            if let Err(error) = client.clear_energy(&token, workspace).await {
                return failed(error);
            }
            let mut stored = sink.stored.lock().await;
            if sink.closed.load(Ordering::SeqCst) {
                return EnergyOutcome::Done;
            }
            stored.energy.deletion_pending = false;
            // The server holds none of this device's days now, whatever
            // was recorded since the deletion was asked for: an upload
            // under way when sharing went off and on again records its
            // days on return, and they must be sent again.
            stored.energy.sent.clear();
            if let Err(error) = self.services.vault.save(&stored).await {
                // Asked again next time; deleting twice is harmless.
                tracing::warn!(%error, "the confirmed deletion was not stored");
            }
            self.energy_wanted.store(stored.energy.on, Ordering::SeqCst);
        }
        if !Self::energy_on(sink).await {
            return EnergyOutcome::Done;
        }
        let days = match tokio::task::spawn_blocking(move || source.days()).await {
            Ok(Ok(days)) => days,
            Ok(Err(error)) => {
                tracing::warn!(%error, "the battery summaries could not be read");
                return EnergyOutcome::Failed("device.energy_unavailable".into());
            }
            Err(_) => return EnergyOutcome::Failed("device.energy_unavailable".into()),
        };
        let sent = sink.stored.lock().await.energy.sent.clone();
        let pending = crate::energy_share::unsent(days, &sent, Utc::now().date_naive());
        let mut refused = None;
        for chunk in pending.chunks(platform_sync::energy::ENERGY_DAYS_MAX) {
            // Turned off meanwhile: stop at once.
            if !Self::energy_on(sink).await {
                return EnergyOutcome::Done;
            }
            let days: Vec<_> = chunk.iter().map(|(day, _)| day.clone()).collect();
            match client.set_energy(&token, workspace, &days).await {
                Ok(_) => self.energy_stored(sink, chunk).await,
                Err(EnergyError::Refused { .. }) => {
                    // Each day alone, so one the server refuses does not
                    // hold back the rest. A refused day is kept as settled:
                    // sent as it is, it would be refused again.
                    for one in chunk {
                        if !Self::energy_on(sink).await {
                            return EnergyOutcome::Done;
                        }
                        match client
                            .set_energy(&token, workspace, std::slice::from_ref(&one.0))
                            .await
                        {
                            Ok(_) => {}
                            Err(EnergyError::Refused { code }) => refused = Some(code),
                            Err(error) => return failed(error),
                        }
                        self.energy_stored(sink, std::slice::from_ref(one)).await;
                    }
                }
                Err(error) => return failed(error),
            }
        }
        refused.map_or(EnergyOutcome::Done, EnergyOutcome::Refused)
    }

    /// One short sync for an app the platform woke in the background, after
    /// a content-free push or a scheduled refresh (ADR 0024, "Continual
    /// sync"). It never overlaps the foreground loop's steps, and stops
    /// within `budget`, the time the platform allows.
    pub async fn wake(&self, budget: Duration) -> Result<WakeOutcome, String> {
        // Registered under the lock sign-out and a wipe take the workspace
        // with, so either the wake sees no workspace or it is stopped before
        // the workspace's storage is deleted.
        if !self.sync_allowed() {
            return self.held_wake(budget).await;
        }
        let (generation, session, reads, finished) = {
            let mut active = self.active.lock().await;
            let Some(active) = active.as_mut() else {
                return Ok(WakeOutcome::NoWorkspace);
            };
            let Some(sync) = self.sync.read().ok().and_then(|sync| sync.clone()) else {
                return Ok(WakeOutcome::NoWorkspace);
            };
            let (sender, finished) = tokio::sync::oneshot::channel();
            active.wakes.retain(|wake| !wake.is_finished());
            active.wakes.push(tokio::spawn(async move {
                let result = sync
                    .wake(MutationContext::new(Uuid::now_v7()), budget)
                    .await;
                let _ = sender.send(result);
            }));
            (
                active.generation,
                active.session.clone(),
                active.reads.clone(),
                finished,
            )
        };
        // Stopped by sign-out or a wipe: the workspace is gone.
        let Ok(result) = finished.await else {
            return Ok(WakeOutcome::NoWorkspace);
        };
        match result {
            Ok(report) => {
                self.synced(generation, &report);
                // A no-op once sign-out or a wipe stopped the reader.
                reads.ask();
                Ok(WakeOutcome::Synced)
            }
            Err(SyncError::OutOfTime) => Ok(WakeOutcome::OutOfTime),
            Err(SyncError::WipeRequired) => {
                self.wipe(generation).await;
                Ok(WakeOutcome::Wiped)
            }
            Err(SyncError::Unauthorized) => match session.refresh().await {
                // The next wake or the foreground loop syncs with the new token.
                Ok(_) => Ok(WakeOutcome::OutOfTime),
                Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)) => {
                    self.wipe(generation).await;
                    Ok(WakeOutcome::Wiped)
                }
                Err(error) => Err(message(&error)),
            },
            Err(error) => Err(error.to_string()),
        }
    }

    /// A wake while syncing is held syncs nothing, but still refreshes the
    /// token within `budget`: a phone revoked while it sits on battery or
    /// mobile data in the background is wiped, as the held loop does in
    /// the foreground.
    async fn held_wake(&self, budget: Duration) -> Result<WakeOutcome, String> {
        let (generation, session) = {
            let active = self.active.lock().await;
            let Some(active) = active.as_ref() else {
                return Ok(WakeOutcome::NoWorkspace);
            };
            (active.generation, active.session.clone())
        };
        // The budget bounds the wait, never the refresh: once the server
        // has rotated the token the new one must be kept, or the spent one
        // would be sent next and revoke the device. The task runs on after
        // the budget, and the session stores what it gets.
        let refresh = tokio::spawn(async move { session.refresh().await });
        match tokio::time::timeout(budget, refresh).await {
            Ok(Ok(Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)))) => {
                self.wipe(generation).await;
                Ok(WakeOutcome::Wiped)
            }
            // Refreshed, offline or out of time: nothing else to do until
            // syncing may run.
            _ => Ok(WakeOutcome::Held),
        }
    }

    pub async fn refresh_tokens(&self) -> Result<(), String> {
        let (generation, session) = {
            let active = self.active.lock().await;
            let Some(active) = active.as_ref() else {
                return Ok(());
            };
            (active.generation, active.session.clone())
        };
        match session.refresh().await {
            Ok(_) => Ok(()),
            Err(AuthError::WipeRequired | AuthError::InvalidGrant(_)) => {
                self.wipe(generation).await;
                Ok(())
            }
            Err(error) => Err(error.to_string()),
        }
    }

    /// Deletes the replica, its key and the stored session, once, for the
    /// workspace this generation opened.
    async fn wipe(&self, generation: u64) {
        let active = {
            let mut active = self.active.lock().await;
            match active.as_ref() {
                Some(current) if current.generation == generation => active.take(),
                _ => None,
            }
        };
        let Some(mut active) = active else {
            return;
        };
        self.begin_forgetting(&active).await;
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.closing();
        // Nothing is watched from now on (ADR 0041 §13), and nothing is
        // shown on the lock screen or reminded of (ADR 0054 §3).
        self.local.arrival().closed();
        self.local.activity().closed();
        self.local.reminders().closed();
        self.local.maps().closed();
        self.local.positions().closed();
        // Plugins hear it before the replica goes, so they can clear what
        // they derived from it; nothing the workspace reports after it is
        // published.
        self.local.feed().clear(&active.tap, ClearReason::Wiped);
        // An assistant call already running finishes before the files go.
        self.local.assistant().drained().await;
        self.local.arrival().drained().await;
        self.local.activity().drained().await;
        self.local.reminders().drained().await;
        self.local.maps().drained().await;
        self.local.positions().drained().await;
        stop_worker(&mut active).await;
        let deleted = self.forget(&active).await;
        // Only now can another sign-in start: nothing of this workspace is
        // left to delete the new one's state.
        let notice = if deleted { WIPED } else { NOT_WIPED };
        self.signed_out(Some(notice.to_owned()));
    }

    /// Answers whether the replica's files are gone.
    async fn forget(&self, active: &Active) -> bool {
        // Held until the stored session is deleted: a save that checked
        // `closed` before it was set finishes first, and none follows.
        let _stored = active.sink.stored.lock().await;
        active.sink.closed.store(true, Ordering::SeqCst);
        // Sharing goes with the session. The server deletes what the
        // device sent when it revokes it, on the web or at a sign-out it
        // heard; `sign_out` asks for the deletion first. Days left after
        // a sign-out the server never heard stay until the device is
        // revoked there or they are 90 days old.
        self.energy_reset(false);
        self.delete_replica(&active.files, active.workspace, true)
            .await
    }

    /// Signs the device out: asks the server to delete the battery days
    /// it shared, if sharing is on or a deletion is pending, and tells it
    /// of the sign-out; then deletes the replica, its key and the stored
    /// session, even when the server cannot be reached (the member can
    /// still revoke the device on the web, which deletes those days too).
    pub async fn sign_out(&self) {
        self.cancel_sign_in();
        let active = self.active.lock().await.take();
        let Some(mut active) = active else {
            if self.phase() == Phase::Demo {
                self.signed_out(None);
            }
            // Whatever the phase says, an open local workspace is closed,
            // and backed up if it changed.
            if let Some(prepared) = self.close_local_copying().await {
                let _writing = self.backup_writing.lock().await;
                let _ = self.finish_auto_backup(prepared).await;
            }
            return;
        };
        self.begin_forgetting(&active).await;
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.closing();
        // Nothing is watched from now on (ADR 0041 §13), and nothing is
        // shown on the lock screen or reminded of (ADR 0054 §3).
        self.local.arrival().closed();
        self.local.activity().closed();
        self.local.reminders().closed();
        self.local.maps().closed();
        self.local.positions().closed();
        self.local.feed().clear(&active.tap, ClearReason::SignedOut);
        self.local.assistant().drained().await;
        self.local.arrival().drained().await;
        self.local.activity().drained().await;
        self.local.reminders().drained().await;
        self.local.maps().drained().await;
        self.local.positions().drained().await;
        stop_worker(&mut active).await;
        let shared = {
            let stored = active.sink.stored.lock().await;
            stored.energy.on || stored.energy.deletion_pending
        };
        let mut energy_deleted = !shared;
        // An upload under way is stopped rather than waited for: it could
        // spend the whole wait, and then neither the deletion nor the
        // sign-out would be sent.
        self.stop_energy_shares();
        let reached = tokio::time::timeout(SIGN_OUT_WAIT, async {
            let token = active.session.access().await.ok()?;
            let client = active.session.client();
            if !energy_deleted {
                // After the stopped upload lets go, never before it; on a
                // budget of its own, so the sign-out is still sent.
                energy_deleted = tokio::time::timeout(SIGN_OUT_ENERGY_WAIT, async {
                    let _exchange = self.energy_lock.lock().await;
                    client.clear_energy(&token, active.workspace).await.is_ok()
                })
                .await
                .unwrap_or(false);
            }
            client.sign_out(&token, active.workspace).await.ok()
        })
        .await
        .ok()
        .flatten()
        .is_some();
        let deleted = self.forget(&active).await;
        let copy = if deleted { COPY_DELETED } else { COPY_KEPT };
        self.signed_out(Some(if reached {
            format!("Signed out. {copy}.")
        } else {
            format!(
                "Signed out. {copy}; the server could not be reached, so revoke the device in Settings → Devices on the web.{}",
                if energy_deleted { "" } else { DAYS_STAY }
            )
        }));
    }

    /// Opens the demonstration workspace the shell built, over `host`. It
    /// takes route messages; it has no server, sync or lease, so it reports
    /// nothing to the change feed.
    pub fn show_demo(&self, host: DeviceHost) -> Result<(), SignInError> {
        let local = self.local_open.try_lock().map_err(|_| SignInError::Busy)?;
        if local.is_some() {
            return Err(SignInError::Busy);
        }
        let mut status = self.status.lock().map_err(|_| SignInError::Busy)?;
        if status.phase != Phase::SignedOut {
            return Err(SignInError::Busy);
        }
        *status = Status {
            phase: Phase::Demo,
            workspace: Some("Demonstration".into()),
            ..Status::default()
        };
        drop(status);
        self.set_bridge(Some(Bridge::new(
            host.with_route_context(self.local.routes().clone()),
        )));
        Ok(())
    }

    // --- Local workspaces ----------------------------------------------------
    //
    // Every change to the list, and every open, close and delete, happens
    // while holding `local_open`, so they never interleave: a delete cannot
    // race an open of the same workspace, and two creates cannot each save
    // a list without the other's workspace.

    fn local_files(&self) -> Arc<SqliteTenantDatabases> {
        self.local_files.clone()
    }

    fn is_local(&self, workspace: Uuid) -> bool {
        self.local_ids
            .lock()
            .map(|ids| ids.contains(&workspace))
            .unwrap_or(true)
    }

    fn remember_local(&self, workspaces: &[LocalWorkspace]) {
        if let Ok(mut ids) = self.local_ids.lock() {
            *ids = workspaces.iter().map(|local| local.id).collect();
        }
    }

    async fn read_local_list(&self) -> Result<Vec<LocalWorkspace>, LocalError> {
        let mut workspaces = self
            .services
            .local_workspaces
            .load()
            .await
            .map_err(|error| LocalError::Storage(error.0))?;
        workspaces.sort_by_key(|local| (local.created_at, local.id));
        self.remember_local(&workspaces);
        Ok(workspaces)
    }

    async fn save_local_list(&self, workspaces: &[LocalWorkspace]) -> Result<(), LocalError> {
        self.services
            .local_workspaces
            .save(workspaces)
            .await
            .map_err(|error| LocalError::Storage(error.0))?;
        self.remember_local(workspaces);
        Ok(())
    }

    /// The device's local workspaces, oldest first.
    pub async fn local_workspaces(&self) -> Result<Vec<LocalWorkspace>, LocalError> {
        let _local = self.local_open.lock().await;
        self.read_local_list().await
    }

    /// Creates a local workspace named `name`, owned by a person made on
    /// the device and called `owner_name`, and opens it. Only while no
    /// workspace is open.
    pub async fn create_local(
        &self,
        name: &str,
        owner_name: &str,
    ) -> Result<LocalWorkspace, LocalError> {
        self.create_local_with(name, owner_name, &[]).await
    }

    /// [`create_local`](Self::create_local), with the carried plugins
    /// `plugins` enabled before the workspace first opens. An unknown
    /// plugin is refused before anything is made; a plugin that cannot be
    /// set up leaves no workspace behind.
    pub async fn create_local_with(
        &self,
        name: &str,
        owner_name: &str,
        plugins: &[String],
    ) -> Result<LocalWorkspace, LocalError> {
        let _mark = self.mark(crate::marks::Action::LocalCreate);
        let carried = crate::plugins::bundled_ids();
        if plugins.iter().any(|plugin| !carried.contains(plugin)) {
            return Err(LocalError::UnknownPlugin);
        }
        let name = local_name(name).ok_or(LocalError::InvalidName)?;
        let owner_name = local_name(owner_name).ok_or(LocalError::InvalidOwnerName)?;
        let mut open = self.local_open.lock().await;
        if open.is_some() || self.phase() != Phase::SignedOut {
            return Err(LocalError::Busy);
        }
        let mut workspaces = self.read_local_list().await?;
        let replica = self
            .services
            .vault
            .load()
            .await
            .ok()
            .flatten()
            .map(|stored| stored.profile.workspace.id);
        // A fresh id never matches the synced replica's or another local
        // one, but the check is cheap and keeps them apart whatever made it.
        let mut id = Uuid::now_v7();
        while replica == Some(id) || workspaces.iter().any(|local| local.id == id) {
            id = Uuid::now_v7();
        }
        let now = Utc::now();
        let mut workspace = LocalWorkspace {
            id,
            name,
            owner_id: Uuid::now_v7(),
            owner_name,
            role_id: Uuid::now_v7(),
            created_at: now,
            opened_at: Some(now),
            auto_backup: None,
            enabled_plugins: Vec::new(),
            arrival: None,
            activity: None,
            reminders: None,
            ways_from_here: false,
            exported_at: None,
            last_backup_earlier_key: false,
        };
        // The key first: a workspace in the list always had one made.
        self.start_local(id).await?;
        // Then its file, the only place one is ever made.
        let files = self.local_files();
        if let Err(error) = files.create(id).await {
            self.abandon_start(id).await;
            return Err(LocalError::Storage(error.to_string()));
        }
        if !plugins.is_empty() {
            let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
            let changes: Vec<(String, bool)> = plugins
                .iter()
                .map(|plugin| (plugin.clone(), true))
                .collect();
            if !matches!(
                crate::plugins::set(
                    &store,
                    id,
                    workspace.owner_id,
                    &changes,
                    &mut workspace.enabled_plugins
                )
                .await,
                Ok(Some(()))
            ) {
                self.abandon_start(id).await;
                return Err(LocalError::PluginRefused);
            }
        }
        workspaces.push(workspace.clone());
        if let Err(error) = self.save_local_list(&workspaces).await {
            self.abandon_start(id).await;
            return Err(error);
        }
        self.open_locked(&mut open, &workspace).await?;
        Ok(workspace)
    }

    /// The plugins the app carries, with whether the open local workspace
    /// has each enabled.
    pub async fn local_plugins(&self) -> Result<Vec<crate::plugins::LocalPlugin>, LocalError> {
        let open = self.local_open.lock().await;
        let (store, workspace, owner) = self.open_local_store(&open).await?;
        let objectless = self
            .local_objectless_plugins
            .read()
            .map(|enabled| enabled.clone())
            .unwrap_or_default();
        crate::plugins::list(&store, workspace, owner, &objectless)
            .await
            .map_err(|_| LocalError::PluginRefused)
    }

    /// Enables or disables carried plugins in the open local workspace.
    /// Disabling keeps the plugin's records, out of service until it is
    /// enabled again.
    pub async fn set_local_plugins(&self, changes: &[(String, bool)]) -> Result<(), LocalError> {
        let open = self.local_open.lock().await;
        let (store, workspace, owner) = self.open_local_store(&open).await?;
        let mut objectless = self
            .local_objectless_plugins
            .read()
            .map(|enabled| enabled.clone())
            .unwrap_or_default();
        match crate::plugins::set(&store, workspace, owner, changes, &mut objectless).await {
            Ok(Some(())) => {}
            Ok(None) => return Err(LocalError::UnknownPlugin),
            Err(_) => return Err(LocalError::PluginRefused),
        }
        // A plugin without objects is enabled in the workspace's entry in
        // the list, kept with it as its automatic backups are.
        let mut workspaces = self.read_local_list().await?;
        if let Some(entry) = workspaces.iter_mut().find(|local| local.id == workspace) {
            if entry.enabled_plugins != objectless {
                entry.enabled_plugins.clone_from(&objectless);
                self.save_local_list(&workspaces).await?;
            }
        }
        if let Ok(mut enabled) = self.local_objectless_plugins.write() {
            *enabled = objectless;
        }
        // A change for the next automatic backup, as a write is.
        self.changed_since_backup.store(true, Ordering::SeqCst);
        // A plugin taken out of service has nothing in progress to show,
        // and nothing to remind of.
        self.local.activity().ask();
        self.local.reminders().ask();
        // Nor may a map still show its records.
        self.local.maps().plugins_changed();
        self.local.positions().ask_sweep();
        Ok(())
    }

    /// The open local workspace's store, id and owner.
    async fn open_local_store(
        &self,
        open: &Option<(Uuid, Arc<SqliteTenantDatabases>)>,
    ) -> Result<(Arc<dyn ObjectStore>, Uuid, Uuid), LocalError> {
        let Some((id, files)) = open else {
            return Err(LocalError::NotOpen);
        };
        let owner = self
            .read_local_list()
            .await?
            .into_iter()
            .find(|local| local.id == *id)
            .map(|local| local.owner_id)
            .ok_or(LocalError::NotFound)?;
        Ok((Arc::new(SqliteObjectStore::new(files.clone())), *id, owner))
    }

    /// Opens the local workspace `id`. Only while no workspace is open.
    pub async fn open_local(&self, id: Uuid) -> Result<(), LocalError> {
        let mut open = self.local_open.lock().await;
        let _mark = self.mark(crate::marks::Action::LocalOpen);
        let mut workspaces = self.read_local_list().await?;
        let workspace = workspaces
            .iter()
            .find(|local| local.id == id)
            .cloned()
            .ok_or(LocalError::NotFound)?;
        self.open_locked(&mut open, &workspace).await?;
        // Remembered for starting in the workspace used last. It is only a
        // hint, so the workspace stays open if the list cannot be saved.
        let now = Utc::now();
        for local in workspaces.iter_mut().filter(|local| local.id == id) {
            local.opened_at = Some(now);
        }
        let _ = self.save_local_list(&workspaces).await;
        Ok(())
    }

    /// Opens the local workspace opened most recently, as the platform's
    /// "start in a local workspace" setting asks: `Ok(None)` when there is
    /// none. Only while no workspace is open.
    pub async fn open_recent_local(&self) -> Result<Option<Uuid>, LocalError> {
        let recent = self
            .local_workspaces()
            .await?
            .into_iter()
            .max_by_key(|local| local.opened_at.unwrap_or(local.created_at));
        let Some(recent) = recent else {
            return Ok(None);
        };
        if let Err(error) = self.open_local(recent.id).await {
            // Tried again when the app is first seen on an unlocked phone
            // (`arrival_foreground`): a launch behind a locked phone
            // cannot read the workspace's file.
            self.recent_local_missed.store(true, Ordering::SeqCst);
            return Err(error);
        }
        self.recent_local_missed.store(false, Ordering::SeqCst);
        Ok(Some(recent.id))
    }

    /// `local_open`, to lock, close or delete the open local workspace. A
    /// batch that empties its recycle bins and holds it gives up at once:
    /// it can be waiting for the file longer than the phone allows.
    async fn local_open_to_close(
        &self,
    ) -> tokio::sync::MutexGuard<'_, Option<(Uuid, Arc<SqliteTenantDatabases>)>> {
        let _waiting = LocalClosing::new(&self.local_closing);
        self.local_open.lock().await
    }

    /// Closes the open local workspace's file without closing the
    /// workspace, as when the phone locks and iOS makes files under
    /// complete protection unreadable. Until [`resume_local`]
    /// (Self::resume_local), no request opens a local file again: one
    /// arriving in the moments before the files become unreadable answers
    /// `409 storage.workspace_locked` instead of holding a file the phone
    /// is about to lock.
    pub async fn suspend_local(&self) {
        let _open = self.local_open_to_close().await;
        let _mark = self.mark(crate::marks::Action::Lock);
        self.local_files.suspend().await;
    }

    /// The phone unlocked: the next request opens the local file again. A
    /// page showing a map is told, for what it could not read meanwhile.
    pub async fn resume_local(&self) {
        let _open = self.local_open.lock().await;
        let _mark = self.mark(crate::marks::Action::Unlock);
        self.local_files.resume().await;
        self.local.maps().ask();
        self.local.positions().ask_sweep();
        // The hours the phone slept did not count towards the next pass.
        self.removal_ask.notify_one();
        // An image the lock kept from being saved is saved now.
        self.file_saves.retry();
        // The lock may have left files that no key opens.
        self.file_sweep.ask();
    }

    /// Checks the open local workspace's clock and, once its removal date
    /// has come, removes what has been in its recycle bins for 15 days (ADR
    /// 0055 §5). `None` when no local workspace is open: a synced
    /// workspace's server does it. A failure removes nothing more and is
    /// tried again at the next pass.
    ///
    /// Each batch holds `local_open`, which every open, close, lock and
    /// delete holds too, so none runs while the workspace is half open or
    /// its files are closed. A batch gives way to a lock, a close or a
    /// delete that waits for it, and is undone; the pass then ends early.
    pub async fn empty_recycle_bins(
        &self,
    ) -> Result<Option<platform_objects::PurgeOutcome>, platform_objects::ObjectError> {
        let started = tokio::time::Instant::now();
        let mut run = platform_objects::PurgeRun::new();
        let mut opened = None;
        let mut outcome = platform_objects::PurgeOutcome::default();
        loop {
            let open = self.local_open.lock().await;
            let Some((id, files)) = open.as_ref() else {
                return Ok(opened.map(|_| outcome));
            };
            // Another workspace opened between two batches: its own task
            // sees to it.
            if *opened.get_or_insert(*id) != *id {
                return Ok(Some(outcome));
            }
            let engine = ObjectService::new(
                Arc::new(SqliteObjectStore::new(files.clone())),
                ObjectCaller::system(*id),
            )
            .with_own_recycle_bin(self.wall_clock());
            let mut closing = self.local_closing.subscribe();
            // Dropped at any moment, a batch is rolled back, or committed
            // with its files left for the sweep.
            let done = tokio::select! {
                biased;
                () = async { let _ = closing.wait_for(|waiting| *waiting > 0).await; } => None,
                done = engine.purge_own_batch(&mut run) => Some(done),
            };
            if run.may_have_removed() {
                // A change for the next automatic backup, as a write is,
                // however the batch ended.
                self.changed_since_backup.store(true, Ordering::SeqCst);
            }
            let Some(done) = done.transpose()? else {
                return Ok(Some(outcome));
            };
            let platform_objects::OwnPurge::Ran {
                purged,
                files: erased,
                more,
            } = done
            else {
                outcome.complete = true;
                return Ok(Some(outcome));
            };
            if purged > 0 {
                outcome.purged += purged;
                outcome.batches += 1;
            }
            outcome.files += erased;
            drop(open);
            if !more {
                outcome.complete = true;
                return Ok(Some(outcome));
            }
            if started.elapsed() >= platform_objects::recycle_bin::PURGE_BUDGET {
                return Ok(Some(outcome));
            }
        }
    }

    /// Starts the open local workspace's passes: at once, then hourly and
    /// whenever the app comes back. The caller holds `local_open`, so the
    /// first waits until the workspace is fully open.
    fn start_emptying_recycle_bins(&self) {
        let me = self.me.clone();
        let ask = self.removal_ask.clone();
        let task = tokio::spawn(async move {
            loop {
                let Some(controller) = me.upgrade() else {
                    return;
                };
                match controller.empty_recycle_bins().await {
                    Ok(Some(outcome)) if outcome.purged > 0 || outcome.files > 0 => {
                        tracing::info!(
                            records = outcome.purged,
                            files = outcome.files,
                            "recycle bins emptied"
                        );
                    }
                    Ok(_) => {}
                    // The phone locked, or the file could not be read.
                    Err(error) => tracing::warn!(%error, "recycle bins not emptied"),
                }
                drop(controller);
                let _ = tokio::time::timeout(EMPTY_BINS_EVERY, ask.notified()).await;
            }
        });
        self.stop_emptying_recycle_bins();
        if let Ok(mut slot) = self.removal_task.lock() {
            *slot = Some(task);
        }
    }

    /// Stops the passes. The caller holds `local_open`, as each batch does,
    /// so none is running.
    fn stop_emptying_recycle_bins(&self) {
        if let Some(task) = self
            .removal_task
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
        {
            task.abort();
        }
    }

    async fn open_locked(
        &self,
        open: &mut Option<(Uuid, Arc<SqliteTenantDatabases>)>,
        workspace: &LocalWorkspace,
    ) -> Result<(), LocalError> {
        // From here on it holds the member's work: never opened while it
        // counts as unfinished.
        self.starting
            .end(workspace.id)
            .map_err(|error| LocalError::Storage(error.to_string()))?;
        {
            let mut status = self.status.lock().map_err(|_| LocalError::Busy)?;
            if status.phase != Phase::SignedOut || open.is_some() {
                return Err(LocalError::Busy);
            }
            *status = Status {
                phase: Phase::Local,
                local_id: Some(workspace.id),
                workspace: Some(workspace.name.clone()),
                member: Some(workspace.owner_name.clone()),
                ..Status::default()
            };
        }
        let files = self.local_files();
        // The file is opened now, so a key or storage problem shows here
        // rather than on the first page. A missing key or file is never
        // made: an empty workspace must not stand in for the member's.
        if let Err(error) = files.pool(workspace.id).await {
            files.close_all().await;
            self.signed_out(None);
            return Err(match error {
                SqliteStoreError::Missing => LocalError::Missing,
                other => LocalError::Storage(other.to_string()),
            });
        }
        // What a newer app changed in the carried plugins reaches the
        // workspace as it opens. A refusal leaves the workspace as it was,
        // still usable, and is tried again on the next open.
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
        if let Err(error) = crate::plugins::upgrade(&store, workspace.id, workspace.owner_id).await
        {
            tracing::warn!(error = %error, "carried plugins not upgraded");
        }
        let record_files = platform_objects::record_files::RecordFiles::new(
            store.clone(),
            Arc::new(files.files().clone()),
            workspace.id,
        );
        self.file_sweep.start(
            workspace.id,
            record_files.clone(),
            self.services.backup_keys.clone(),
            self.file_saves.clone(),
        );
        let host = DeviceHost::standalone_with_clock(
            store,
            workspace.id,
            crate::LocalOwner {
                user_id: workspace.owner_id,
                display_name: workspace.owner_name.clone(),
                role_id: workspace.role_id,
            },
            Workspace {
                name: workspace.name.clone(),
            },
            self.wall_clock(),
        );
        self.local.positions().kept_in(workspace.id, files.clone());
        *open = Some((workspace.id, files));
        self.changed_since_backup.store(false, Ordering::SeqCst);
        // After that, since an image that waited is a change.
        self.file_saves.open(workspace.id, record_files.clone());
        if let Ok(mut enabled) = self.local_objectless_plugins.write() {
            enabled.clone_from(&workspace.enabled_plugins);
        }
        let host = host
            .with_objectless_plugins(self.local_objectless_plugins.clone())
            .with_files(crate::file_saves::WorkspaceFiles {
                saves: self.file_saves.clone(),
                files: record_files,
            })
            .with_closing(crate::Closing {
                waiting: self.local_closing.clone(),
                changed: self.changed_since_backup.clone(),
            });
        self.local
            .arrival()
            .set_settings(workspace.arrival.clone().unwrap_or_default());
        self.local
            .activity()
            .set_settings(workspace.activity.clone().unwrap_or_default());
        self.local
            .reminders()
            .set_settings(workspace.reminders.clone().unwrap_or_default());
        self.local.maps().set_ways_allowed(workspace.ways_from_here);
        // Not `Ready`, so the assistant stays signed out.
        self.set_bridge(Some(Bridge::new(host)));
        self.start_emptying_recycle_bins();
        Ok(())
    }

    /// Closes the open local workspace, back to the sign-in screen. Its
    /// files stay.
    pub async fn close_local(self: &Arc<Self>) {
        // Copied as it closes, when backups are on and it changed, then
        // written to the folder in a task of its own: the close never
        // waits for a provider. A failure is kept for the bar.
        let Some(prepared) = self.close_local_copying().await else {
            return;
        };
        let controller = self.clone();
        let delivery = tokio::spawn(async move {
            let _writing = controller.backup_writing.lock().await;
            let _ = controller.finish_auto_backup(prepared).await;
        });
        self.track_delivery(delivery);
    }

    /// Closes the open local workspace, and answers the backup copied as
    /// it closed, still to be written to its folder.
    async fn close_local_copying(&self) -> Option<PreparedBackup> {
        let mut open = self.local_open_to_close().await;
        let prepared = match open.as_ref() {
            Some(_) => self
                .prepare_auto_backup(&open, crate::auto_backup::BackupTrigger::Closing)
                .await
                .ok(),
            None => None,
        };
        self.close_locked(&mut open, Closing::ByMember).await;
        prepared.filter(|prepared| matches!(prepared, PreparedBackup::Copied { .. }))
    }

    /// Waits until every backup copied as a workspace closed, or asked for
    /// by a new recovery key, has reached its folder, or failed.
    pub async fn backups_written(&self) {
        let deliveries = self
            .deliveries
            .lock()
            .map(|mut deliveries| std::mem::take(&mut *deliveries))
            .unwrap_or_default();
        for delivery in deliveries {
            let _ = delivery.await;
        }
    }

    /// The app is exiting: stops the signed-in workspace's sync, closes the
    /// open local workspace and waits until no connection to any workspace
    /// file is left open. Unlike [`sign_out`](Self::sign_out) it keeps the
    /// files, their keys and the stored session, so the next launch
    /// reopens them. Local files stay closed, refusing to reopen, until
    /// [`resume_local`](Self::resume_local).
    ///
    /// A file left open when the process ends is closed by its
    /// connection's own thread, which can still be freeing SQLCipher's
    /// memory while the process's exit handlers free the same library: an
    /// intermittent `double free` at exit. Closing first leaves nothing
    /// for those threads to do.
    pub async fn shut_down(&self) {
        self.cancel_sign_in();
        let active = self.active.lock().await.take();
        if let Some(mut active) = active {
            self.generation.fetch_add(1, Ordering::SeqCst);
            self.closing();
            // The member is still signed in: what the phone watches stays
            // (ADR 0041 §13), and no read of the workspace is left.
            self.local.arrival().detached();
            self.local.arrival().drained().await;
            // Nor does quitting end what the lock screen shows: the next
            // launch ends it if it is no longer true (ADR 0054 §3).
            self.local.activity().detached();
            // The reminders already written are shown with the app closed.
            self.local.reminders().detached();
            self.local.maps().closed();
            self.local.positions().closed();
            self.local.activity().drained().await;
            self.local.reminders().drained().await;
            self.local.maps().drained().await;
            self.local.positions().drained().await;
            self.local.assistant().drained().await;
            stop_worker(&mut active).await;
            // Suspended, not just closed: a request still holding the old
            // bridge cannot reopen a file once it is closed. `resume`
            // opens the workspace over new files.
            active.files.suspend().await;
            // Nothing is open: a later `resume` reopens the workspace.
            self.signed_out(None);
        }
        // Backups on their way to a folder get a moment to finish; one cut
        // short is still marked pending, and is made again next time.
        let deliveries = self
            .deliveries
            .lock()
            .map(|mut deliveries| std::mem::take(&mut *deliveries))
            .unwrap_or_default();
        for mut delivery in deliveries {
            if tokio::time::timeout(SIGN_OUT_WAIT, &mut delivery)
                .await
                .is_err()
            {
                delivery.abort();
                let _ = delivery.await;
            }
        }
        let mut open = self.local_open_to_close().await;
        // A change not yet backed up is kept for the next launch.
        if let Some((id, _)) = open.as_ref() {
            if self.changed_since_backup.swap(false, Ordering::SeqCst) {
                let _ = self
                    .update_entry(*id, |auto| {
                        if auto.folder.is_some() {
                            auto.pending = true;
                        }
                    })
                    .await;
            }
        }
        self.close_locked(&mut open, Closing::Quitting).await;
        // A workspace that failed to open, or a backup, may have opened a
        // local file without leaving it open; none reopens after this.
        self.local_files.suspend().await;
    }

    async fn close_locked(
        &self,
        open: &mut Option<(Uuid, Arc<SqliteTenantDatabases>)>,
        closing: Closing,
    ) {
        let Some((_, files)) = open.take() else {
            return;
        };
        self.stop_emptying_recycle_bins();
        if closing == Closing::ByMember {
            // The file stays, and nobody may open it again to delete what is
            // out of date (ADR 0046 §4.4).
            self.local.positions().forget().await;
        }
        // Leaves the arrival prompt's watch list as it is.
        self.set_bridge(None);
        if closing == Closing::ByMember {
            // The member closed or deleted it: nothing is watched from
            // now on (ADR 0041 §13).
            self.local.arrival().closed();
            // Nor is anything of it shown on the lock screen or reminded
            // of.
            self.local.activity().closed();
            self.local.reminders().closed();
        }
        // No read of it is left when its files close.
        self.local.arrival().drained().await;
        self.local.activity().drained().await;
        self.local.reminders().drained().await;
        self.local.maps().drained().await;
        self.local.positions().drained().await;
        self.file_saves.close().await;
        self.file_sweep.stop().await;
        files.close_all().await;
        self.signed_out(None);
    }

    /// Deletes the local workspace `id`: closes it if it is open, deletes
    /// its files and destroys its key (#308), then removes it from the
    /// list. It cannot be undone. The shell confirms with the member and
    /// asks for the phone's own owner check before it calls this.
    pub async fn delete_local(&self, id: Uuid) -> Result<(), LocalError> {
        // Another workspace than the open one goes without closing it, so
        // the open one's purge goes on; this waits for its batch.
        let is_open = self
            .status
            .lock()
            .is_ok_and(|status| status.local_id == Some(id));
        let mut open = if is_open {
            self.local_open_to_close().await
        } else {
            self.local_open.lock().await
        };
        let _mark = self.mark(crate::marks::Action::LocalDelete);
        let workspaces = self.read_local_list().await?;
        if !workspaces.iter().any(|local| local.id == id) {
            return Err(LocalError::NotFound);
        }
        if matches!(&*open, Some((current, _)) if *current == id) {
            self.close_locked(&mut open, Closing::ByMember).await;
        }
        // Kept in the list until the files and key are gone, so a failure
        // can be retried; the key is never made again, so the workspace
        // cannot reopen meanwhile.
        self.local_files()
            .wipe(id)
            .await
            .map_err(|error| LocalError::Storage(error.to_string()))?;
        self.file_saves.forget(id);
        // Its backups then need their recovery key to be restored, on
        // this device and the member's others. Removing a key that was
        // never shared is not an error.
        self.unshare_backup_key(id).await?;
        self.services
            .backup_keys
            .forget(id)
            .await
            .map_err(|error| LocalError::Storage(error.to_string()))?;
        let remaining: Vec<LocalWorkspace> = workspaces
            .into_iter()
            .filter(|local| local.id != id)
            .collect();
        self.save_local_list(&remaining).await
    }

    /// The open local workspace's entry in the list.
    async fn open_entry(
        &self,
        open: &Option<(Uuid, Arc<SqliteTenantDatabases>)>,
    ) -> Result<LocalWorkspace, LocalError> {
        let Some((id, _)) = open else {
            return Err(LocalError::NotOpen);
        };
        self.read_local_list()
            .await?
            .into_iter()
            .find(|local| local.id == *id)
            .ok_or(LocalError::NotOpen)
    }

    /// The id of the open local workspace's backup key, if it was ever
    /// backed up (ADR 0024, "Export to Files and backup to a folder").
    pub async fn backup_key_id(&self) -> Result<Option<String>, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        Ok(self
            .services
            .backup_keys
            .get(workspace.id)
            .await
            .map_err(|error| LocalError::Storage(error.to_string()))?
            .map(|stored| stored.key.id))
    }

    /// Makes a new recovery key for the open local workspace and returns
    /// it, to be shown once. Later backups use the new key; earlier ones
    /// still need the old recovery key, and the workspace's entry keeps
    /// that the last one does. The shell asks for the device's owner check
    /// first.
    ///
    /// When the workspace's key is in the store the member's other devices
    /// share, the new key replaces it there before it replaces the device's
    /// own; if either step fails, nothing changes and no recovery key is
    /// shown, so the shared store never keeps a key nothing here knows of.
    pub async fn new_recovery_key(&self) -> Result<String, LocalError> {
        self.replace_recovery_key().await.map(|(_, key)| key)
    }

    /// [`Self::new_recovery_key`], with the workspace whose key it is, for
    /// [`Self::back_up_under_new_key`].
    pub async fn replace_recovery_key(&self) -> Result<(Uuid, String), LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        let previous = self
            .services
            .backup_keys
            .get(workspace.id)
            .await
            .map_err(storage)?;
        let shared = match (self.services.backup_keys.shared(), &previous) {
            (Some(shared), Some(previous)) => {
                let held = shared.find(&previous.key.id).await.map_err(storage)?;
                held.map(|_| (shared, previous.key.clone()))
            }
            _ => None,
        };
        let recovery = crate::backup::RecoveryKey::generate().map_err(storage)?;
        let stored = crate::backup::StoredBackupKey::new(recovery.backup_key().map_err(storage)?)
            .map_err(storage)?;
        // Before the key itself: a key replaced without it would leave the
        // member thinking that their new key restores the last backup.
        // Kept before any backup is known too: one under the earlier key may
        // still be on its way to the folder.
        let noted = previous.is_some() && !workspace.last_backup_earlier_key;
        if noted {
            self.set_last_backup_earlier_key(workspace.id, true).await?;
        }
        let replaced = self
            .replace_backup_key(workspace.id, &stored, shared.as_ref())
            .await;
        if let Err(error) = replaced {
            if noted {
                let _ = self.set_last_backup_earlier_key(workspace.id, false).await;
            }
            return Err(error);
        }
        Ok((workspace.id, recovery.display()))
    }

    /// Puts `stored` in place of the workspace's backup key, in the shared
    /// store first when the old key is there; on a failure both stores are
    /// put back as they were, as far as they allow.
    async fn replace_backup_key(
        &self,
        workspace: Uuid,
        stored: &crate::backup::StoredBackupKey,
        shared: Option<&(
            Arc<dyn crate::backup::SharedBackupKeys>,
            crate::backup::BackupKey,
        )>,
    ) -> Result<(), LocalError> {
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        if let Some((shared, old)) = shared {
            shared.put(&stored.key).await.map_err(storage)?;
            if let Err(error) = shared.remove(&old.id).await {
                let _ = shared.remove(&stored.key.id).await;
                return Err(storage(error));
            }
        }
        if let Err(error) = self.services.backup_keys.put(workspace, stored).await {
            if let Some((shared, old)) = shared {
                let _ = shared.put(old).await;
                let _ = shared.remove(&stored.key.id).await;
            }
            return Err(storage(error));
        }
        Ok(())
    }

    async fn set_last_backup_earlier_key(&self, id: Uuid, earlier: bool) -> Result<(), LocalError> {
        self.change_entry(id, |entry| entry.last_backup_earlier_key = earlier)
            .await
            .map(drop)
    }

    /// Whether the open local workspace's backup key is in the store the
    /// member's other devices share; `None` on a device without one. Read
    /// from the store itself, since another device can add or remove the
    /// same key.
    pub async fn key_sharing(&self) -> Result<Option<bool>, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        let Some(shared) = self.services.backup_keys.shared() else {
            return Ok(None);
        };
        let Some(stored) = self
            .services
            .backup_keys
            .get(workspace.id)
            .await
            .map_err(storage)?
        else {
            return Ok(Some(false));
        };
        Ok(Some(
            shared
                .find(&stored.key.id)
                .await
                .map_err(storage)?
                .is_some(),
        ))
    }

    /// Keeps the backup key of the local workspace `expected` where the
    /// member's other devices find it, or, with `on` false, removes it from
    /// there. `expected` must be the open workspace: the shell names the
    /// one it asked the owner check about, so a workspace opened meanwhile
    /// is refused. Refused until the workspace has a backup key.
    pub async fn share_backup_key(&self, expected: Uuid, on: bool) -> Result<bool, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        if workspace.id != expected {
            return Err(LocalError::NotOpen);
        }
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        let shared = self
            .services
            .backup_keys
            .shared()
            .ok_or(LocalError::KeySharingUnavailable)?;
        let stored = self
            .services
            .backup_keys
            .get(workspace.id)
            .await
            .map_err(storage)?;
        match (on, stored) {
            (true, None) => return Err(LocalError::RecoveryKeyFirst),
            (true, Some(stored)) => shared.put(&stored.key).await.map_err(storage)?,
            (false, Some(stored)) => shared.remove(&stored.key.id).await.map_err(storage)?,
            (false, None) => {}
        }
        Ok(on)
    }

    /// Removes a workspace's backup key from the shared store, where the
    /// device has one.
    async fn unshare_backup_key(&self, workspace: Uuid) -> Result<(), LocalError> {
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        let Some(shared) = self.services.backup_keys.shared() else {
            return Ok(());
        };
        if let Some(stored) = self
            .services
            .backup_keys
            .get(workspace)
            .await
            .map_err(storage)?
        {
            shared.remove(&stored.key.id).await.map_err(storage)?;
        }
        Ok(())
    }

    /// Makes and keeps a new backup key, returning its recovery key and
    /// the key as kept.
    async fn make_backup_key(
        &self,
        workspace: Uuid,
    ) -> Result<(String, crate::backup::StoredBackupKey), LocalError> {
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        let recovery = crate::backup::RecoveryKey::generate().map_err(storage)?;
        let stored = crate::backup::StoredBackupKey::new(recovery.backup_key().map_err(storage)?)
            .map_err(storage)?;
        self.services
            .backup_keys
            .put(workspace, &stored)
            .await
            .map_err(storage)?;
        Ok((recovery.display(), stored))
    }

    /// Writes an encrypted backup of the open local workspace into
    /// `directory`, which the shell then hands to the system's export
    /// sheet or copies into the member's folder. The first backup makes the
    /// workspace's backup key, and its recovery key is returned to be shown
    /// once.
    pub async fn export_backup(
        &self,
        directory: &std::path::Path,
    ) -> Result<BackupExport, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        // A key made here is used as made, not read back: a failed read
        // after it was kept would leave a key whose recovery key was never
        // shown.
        let (recovery_key, stored) = match self
            .services
            .backup_keys
            .get(workspace.id)
            .await
            .map_err(storage)?
        {
            Some(stored) => (None, stored),
            None => {
                let (recovery_key, stored) = self.make_backup_key(workspace.id).await?;
                (Some(recovery_key), stored)
            }
        };
        let made_at = Utc::now();
        let path = match self
            .copy_backup(&workspace, &stored, directory, false, made_at)
            .await
        {
            Ok(path) => path,
            Err(error) => {
                // A key made for this backup was never shown: forgotten, so
                // the next backup makes one and shows its recovery key.
                if recovery_key.is_some() {
                    let _ = self.services.backup_keys.forget(workspace.id).await;
                }
                return Err(error);
            }
        };
        Ok(BackupExport {
            path,
            recovery_key,
            workspace: workspace.id,
            made_at,
            key_id: stored.key.id,
        })
    }

    /// Keeps when `backup` was made, once the export sheet says that the
    /// member saved it: a backup nobody kept is none. The workspace may
    /// have been closed while the sheet was open.
    pub async fn backup_saved(&self, backup: &BackupExport) -> Result<(), LocalError> {
        let _open = self.local_open.lock().await;
        let current = self.current_backup_key(backup.workspace).await;
        self.change_entry(backup.workspace, |entry| {
            // A date still to come was kept while the clock was ahead, and
            // would hide this backup and every later one.
            let now = Utc::now();
            let made_at = backup.made_at.min(now);
            entry.exported_at = entry.exported_at.filter(|at| *at <= now);
            if let Some(auto) = entry.auto_backup.as_mut() {
                auto.last_backup_at = auto.last_backup_by(now);
            }
            entry.note_backup_key(made_at, &backup.key_id, current.as_ref());
            entry.exported_at = entry.exported_at.max(Some(made_at));
        })
        .await
        .map(drop)
        .map_err(|error| match error {
            LocalError::NotOpen => LocalError::NotFound,
            other => other,
        })
    }

    /// The workspace's backup key now, or nothing when it cannot be read.
    async fn current_backup_key(&self, id: Uuid) -> Option<crate::backup::StoredBackupKey> {
        self.services.backup_keys.get(id).await.ok().flatten()
    }

    /// Copies the workspace's file into `directory` as a backup under
    /// `stored`, and answers the backup's path. An `automatic` backup is
    /// named apart from a manual export, so only automatic ones rotate. It
    /// says that it was made at `now`.
    async fn copy_backup(
        &self,
        workspace: &LocalWorkspace,
        stored: &crate::backup::StoredBackupKey,
        directory: &std::path::Path,
        automatic: bool,
        now: DateTime<Utc>,
    ) -> Result<std::path::PathBuf, LocalError> {
        let name = if automatic {
            crate::backup::automatic_backup_file_name(stored, now)
        } else {
            crate::backup::backup_file_name(stored, now)
        };
        let path = directory.join(name);
        let manifest = BackupManifest {
            format: crate::backup::BACKUP_FORMAT,
            key_id: stored.key.id.clone(),
            set_id: stored.set_id.clone(),
            made_at: now,
            workspace: LocalWorkspace {
                opened_at: None,
                auto_backup: None,
                enabled_plugins: Vec::new(),
                arrival: None,
                activity: None,
                reminders: None,
                ways_from_here: false,
                exported_at: None,
                last_backup_earlier_key: false,
                ..workspace.clone()
            },
        };
        let manifest = serde_json::to_string(&manifest)
            .map_err(|error| LocalError::Storage(error.to_string()))?;
        std::fs::create_dir_all(directory)
            .map_err(|error| LocalError::Storage(error.to_string()))?;
        self.local_files()
            .export_copy(workspace.id, &path, &stored.key.key, &manifest)
            .await
            .map_err(|error| match error {
                SqliteStoreError::Missing => LocalError::Missing,
                other => LocalError::Storage(other.to_string()),
            })?;
        Ok(path)
    }

    /// Turns automatic backups on for the open local workspace, to
    /// `folder`, and backs it up at once. Refused until the workspace has
    /// a backup key: one is never made automatically, since its recovery
    /// key would never be shown. The shell asks for the device's owner
    /// check first.
    pub async fn choose_backup_folder(
        &self,
        folder: crate::auto_backup::BackupFolder,
    ) -> Result<crate::auto_backup::BackupStatus, LocalError> {
        let _writing = self.backup_writing.lock().await;
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        if self
            .services
            .backup_keys
            .get(workspace.id)
            .await
            .map_err(|error| LocalError::Storage(error.to_string()))?
            .is_none()
        {
            return Err(LocalError::RecoveryKeyFirst);
        }
        self.update_entry(workspace.id, |auto| {
            auto.folder = Some(folder);
            auto.failure = None;
        })
        .await?;
        let prepared = self
            .prepare_auto_backup(&open, crate::auto_backup::BackupTrigger::Chosen)
            .await?;
        drop(open);
        self.finish_auto_backup(prepared).await
    }

    /// Turns automatic backups off for the open local workspace. The
    /// backups already in the folder stay.
    pub async fn stop_backups(&self) -> Result<crate::auto_backup::BackupStatus, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        let auto = self
            .update_entry(workspace.id, |auto| {
                auto.folder = None;
                auto.failure = None;
            })
            .await?;
        Ok((&auto).into())
    }

    /// The open local workspace's automatic backups, for its bar.
    pub async fn backup_status(&self) -> Result<crate::auto_backup::BackupStatus, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        Ok((&workspace.auto_backup.unwrap_or_default()).into())
    }

    /// Backs the open local workspace up to its folder if `trigger` makes
    /// one due (see [`crate::auto_backup::due`]). `Ok(None)` when no local
    /// workspace is open.
    pub async fn auto_backup(
        &self,
        trigger: crate::auto_backup::BackupTrigger,
    ) -> Result<Option<crate::auto_backup::BackupStatus>, LocalError> {
        let _writing = self.backup_writing.lock().await;
        let prepared = {
            let open = self.local_open.lock().await;
            if open.is_none() {
                return Ok(None);
            }
            self.prepare_auto_backup(&open, trigger).await?
        };
        self.finish_auto_backup(prepared).await.map(Some)
    }

    /// After [`Self::replace_recovery_key`], backs `workspace` up under its
    /// new key if automatic backups are on, in a task of its own. It waits
    /// for a backup already on its way, which is under the earlier key, and
    /// then runs once: not if that is no longer the open workspace, nor if a
    /// backup under the new key was made meanwhile.
    pub fn back_up_under_new_key(self: &Arc<Self>, workspace: Uuid) {
        let controller = self.clone();
        self.track_delivery(tokio::spawn(async move {
            let _writing = controller.backup_writing.lock().await;
            let prepared = {
                let open = controller.local_open.lock().await;
                if open.as_ref().map(|(id, _)| *id) != Some(workspace) {
                    return;
                }
                controller
                    .prepare_auto_backup(&open, crate::auto_backup::BackupTrigger::NewKey)
                    .await
            };
            // A failure to write it is kept for the bar.
            let outcome = match prepared {
                Ok(prepared) => controller.finish_auto_backup(prepared).await.map(drop),
                Err(error) => Err(error),
            };
            if let Err(error) = outcome {
                tracing::warn!(
                    code = error.code(),
                    "a backup under a new recovery key could not be made"
                );
            }
        }));
    }

    /// Keeps a backup's task, so quitting gives it a moment to finish.
    fn track_delivery(&self, delivery: JoinHandle<()>) {
        if let Ok(mut deliveries) = self.deliveries.lock() {
            deliveries.retain(|delivery| !delivery.is_finished());
            deliveries.push(delivery);
        }
    }

    /// Changes the workspace's automatic backups in the list and saves it,
    /// answering them as saved.
    async fn update_entry(
        &self,
        id: Uuid,
        change: impl FnOnce(&mut crate::auto_backup::AutoBackup),
    ) -> Result<crate::auto_backup::AutoBackup, LocalError> {
        self.change_entry(id, |entry| change_auto(entry, change))
            .await
    }

    /// Changes the workspace's entry in the list and saves it, answering
    /// what `change` did.
    async fn change_entry<T>(
        &self,
        id: Uuid,
        change: impl FnOnce(&mut LocalWorkspace) -> T,
    ) -> Result<T, LocalError> {
        let mut workspaces = self.read_local_list().await?;
        let entry = workspaces
            .iter_mut()
            .find(|local| local.id == id)
            .ok_or(LocalError::NotOpen)?;
        let answer = change(entry);
        self.save_local_list(&workspaces).await?;
        Ok(answer)
    }

    /// Under `local_open`: decides whether a backup is due and, if it is,
    /// makes the encrypted copy. The folder is written afterwards, without
    /// the lock, so a slow provider never holds the workspace, a lock of
    /// the phone, or a delete.
    async fn prepare_auto_backup(
        &self,
        open: &Option<(Uuid, Arc<SqliteTenantDatabases>)>,
        trigger: crate::auto_backup::BackupTrigger,
    ) -> Result<PreparedBackup, LocalError> {
        let workspace = self.open_entry(open).await?;
        let auto = workspace.auto_backup.clone().unwrap_or_default();
        let changed = self.changed_since_backup.swap(false, Ordering::SeqCst);
        let now = Utc::now();
        // One under an earlier recovery key is none that the member's
        // current key restores: due at once, not after a change or a day.
        let known = crate::auto_backup::AutoBackup {
            last_backup_at: auto
                .last_backup_at
                .filter(|_| !workspace.last_backup_needs_earlier_key()),
            ..auto.clone()
        };
        let Some(folder) = auto
            .folder
            .clone()
            .filter(|_| crate::auto_backup::due(trigger, &known, changed, now))
        else {
            if changed {
                self.changed_since_backup.store(true, Ordering::SeqCst);
            }
            return Ok(PreparedBackup::NotDue(auto));
        };
        let copy = self.copy_for_folder(&workspace).await;
        // Until it reaches the folder: a quit or a crash before then leaves
        // it to be made again.
        if copy.is_ok() {
            let _ = self
                .update_entry(workspace.id, |auto| auto.pending = true)
                .await;
        }
        Ok(PreparedBackup::Copied {
            workspace: workspace.id,
            folder,
            copy,
            at: now,
        })
    }

    /// Makes the encrypted copy for the folder, in a directory of its own
    /// that [`Self::finish_auto_backup`] deletes.
    async fn copy_for_folder(
        &self,
        workspace: &LocalWorkspace,
    ) -> Result<FolderCopy, crate::auto_backup::BackupProblem> {
        use crate::auto_backup::BackupProblem;
        let Ok(Some(stored)) = self.services.backup_keys.get(workspace.id).await else {
            return Err(BackupProblem::NoBackupKey);
        };
        let scratch = self
            .backup_scratch
            .join(Uuid::new_v4().simple().to_string());
        let copied = self
            .copy_backup(workspace, &stored, &scratch, true, Utc::now())
            .await;
        let named = copied.ok().and_then(|path| {
            let name = path.file_name()?.to_str()?.to_owned();
            Some((path, name))
        });
        let Some((path, name)) = named else {
            remove_scratch(&scratch);
            return Err(BackupProblem::Failed);
        };
        Ok(FolderCopy {
            scratch,
            path,
            name,
            set_id: stored.set_id,
            key_id: stored.key.id,
        })
    }

    /// Writes the copy into the folder, deletes it here, and keeps how it
    /// went with the workspace's entry.
    async fn finish_auto_backup(
        &self,
        prepared: PreparedBackup,
    ) -> Result<crate::auto_backup::BackupStatus, LocalError> {
        use crate::auto_backup::BackupFailure;
        let (workspace, folder, copy, now) = match prepared {
            PreparedBackup::NotDue(auto) => return Ok((&auto).into()),
            PreparedBackup::Copied {
                workspace,
                folder,
                copy,
                at,
            } => (workspace, folder, copy, at),
        };
        let written = match copy {
            Ok(copy) => {
                let written = self.send_to_folder(&folder, &copy).await;
                remove_scratch(&copy.scratch);
                written.map(|refreshed| (refreshed, copy.key_id))
            }
            Err(problem) => Err(problem),
        };
        let open = self.local_open.lock().await;
        if written.is_err() && open.as_ref().map(|(id, _)| *id) == Some(workspace) {
            // Still to be backed up.
            self.changed_since_backup.store(true, Ordering::SeqCst);
        }
        let current = self.current_backup_key(workspace).await;
        let auto = self
            .change_entry(workspace, |entry| {
                // The member may have made a new recovery key while this one
                // was written.
                if let Ok((_, key_id)) = &written {
                    entry.note_backup_key(now, key_id, current.as_ref());
                }
                change_auto(entry, |auto| {
                    // The member may have stopped backups, or chosen another
                    // folder, while this one was written.
                    let same = auto.folder.as_ref() == Some(&folder);
                    match written {
                        Ok((refreshed, _)) => {
                            auto.last_backup_at = Some(now);
                            auto.failure = None;
                            auto.pending = false;
                            if let (Some(bookmark), true) = (refreshed, same) {
                                if let Some(folder) = auto.folder.as_mut() {
                                    folder.bookmark = bookmark;
                                }
                            }
                        }
                        Err(problem) => {
                            if same {
                                auto.failure = Some(BackupFailure { at: now, problem });
                                if problem.stops() {
                                    auto.folder = None;
                                }
                            }
                        }
                    }
                })
            })
            .await?;
        drop(open);
        if let Some(failure) = &auto.failure {
            tracing::warn!(code = failure.problem.code(), "an automatic backup failed");
        }
        Ok((&auto).into())
    }

    /// Hands the copy to the platform, then deletes the set's backups
    /// beyond the newest five. Each step waits at most [`FOLDER_WAIT`].
    /// Answers a refreshed bookmark, if the platform gave one.
    async fn send_to_folder(
        &self,
        folder: &crate::auto_backup::BackupFolder,
        copy: &FolderCopy,
    ) -> Result<Option<Vec<u8>>, crate::auto_backup::BackupProblem> {
        use crate::auto_backup::BackupProblem;
        let folders = &self.services.backup_folders;
        let write = tokio::time::timeout(
            FOLDER_WAIT,
            folders.write(&folder.bookmark, &copy.path, &copy.name),
        )
        .await
        .map_err(|_| BackupProblem::Failed)??;
        let bookmark = write
            .refreshed
            .clone()
            .unwrap_or_else(|| folder.bookmark.clone());
        let superseded = crate::auto_backup::superseded(&write.names, &copy.set_id, &copy.name);
        if !superseded.is_empty() {
            // The new backup is complete; whatever is left behind is
            // deleted next time.
            match tokio::time::timeout(FOLDER_WAIT, folders.delete(&bookmark, &superseded)).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "older backups could not be deleted"),
                Err(_) => tracing::warn!("deleting older backups took too long"),
            }
        }
        Ok(write.refreshed)
    }

    /// Restores the backup at `source` as a local workspace on this
    /// device, closed. The key is the one the device holds for the
    /// backup's key id when the file is still named as the device named it,
    /// or else the one `recovery_key` stands for. Only while no workspace
    /// is open. A workspace already on the device, local or synced, is not
    /// replaced.
    pub async fn restore_backup(
        &self,
        source: &std::path::Path,
        recovery_key: Option<&str>,
    ) -> Result<LocalWorkspace, LocalError> {
        let open = self.local_open.lock().await;
        if open.is_some() || self.phase() != Phase::SignedOut {
            return Err(LocalError::Busy);
        }
        let storage = |error: KeyError| LocalError::Storage(error.to_string());
        // The key, and the id it is known by: derived from the recovery
        // key, or the one the file's name gave to find a held key.
        let (key_id, key) = match recovery_key.map(str::trim).filter(|text| !text.is_empty()) {
            Some(text) => {
                let derived = crate::backup::RecoveryKey::parse(text)
                    .ok_or(LocalError::RecoveryKeyInvalid)?
                    .backup_key()
                    .map_err(storage)?;
                (derived.id, derived.key)
            }
            None => {
                let id = source
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(crate::backup::key_id_in_name)
                    .ok_or(LocalError::RecoveryKeyNeeded)?;
                let held = match self.services.backup_keys.find(&id).await.map_err(storage)? {
                    Some(held) => held,
                    // Kept by the member's other device. A store that
                    // cannot be read is no reason to refuse the restore:
                    // the member is asked for the recovery key instead.
                    None => {
                        let shared = self
                            .services
                            .backup_keys
                            .shared()
                            .ok_or(LocalError::RecoveryKeyNeeded)?;
                        shared
                            .find(&id)
                            .await
                            .ok()
                            .flatten()
                            .ok_or(LocalError::RecoveryKeyNeeded)?
                    }
                };
                (id, held)
            }
        };
        let files = self.local_files();
        let copy_error = |error: SqliteStoreError| match error {
            SqliteStoreError::NotACopy => LocalError::NotABackup,
            SqliteStoreError::NewerCopy => LocalError::BackupTooNew,
            SqliteStoreError::Exists => LocalError::AlreadyHere,
            other => LocalError::Storage(other.to_string()),
        };
        let manifest = files
            .read_copy_manifest(source, &key)
            .await
            .map_err(copy_error)?;
        let manifest: BackupManifest =
            serde_json::from_str(&manifest).map_err(|_| LocalError::NotABackup)?;
        if manifest.format != crate::backup::BACKUP_FORMAT {
            return Err(LocalError::BackupTooNew);
        }
        // A backup names the key that opens it and a set id of its own
        // shape; one that claims another key, or a set id that is not one,
        // was not made by this app.
        if manifest.key_id != key_id || !crate::backup::valid_set_id(&manifest.set_id) {
            return Err(LocalError::NotABackup);
        }
        let mut workspace = manifest.workspace;
        // The names were checked when the workspace was made; a backup is
        // read as untrusted all the same.
        workspace.name = local_name(&workspace.name).ok_or(LocalError::NotABackup)?;
        workspace.owner_name = local_name(&workspace.owner_name).ok_or(LocalError::NotABackup)?;
        workspace.opened_at = None;
        // What each device chooses for itself is never a backup's, whatever
        // the backup says: it starts off.
        workspace.auto_backup = None;
        workspace.arrival = None;
        workspace.activity = None;
        workspace.reminders = None;
        workspace.ways_from_here = false;
        // The backup it comes from is one it has; a clock set ahead when
        // it was made does not make it newer than now.
        workspace.exported_at = Some(manifest.made_at.min(Utc::now()));
        workspace.last_backup_earlier_key = false;
        let id = workspace.id;
        let mut workspaces = self.read_local_list().await?;
        let replica = self
            .services
            .vault
            .load()
            .await
            .ok()
            .flatten()
            .map(|stored| stored.profile.workspace.id);
        if replica == Some(id) || workspaces.iter().any(|local| local.id == id) {
            return Err(LocalError::AlreadyHere);
        }
        match self.leftover(id).await? {
            // What a restore left that the app ended in the middle of.
            Leftover::Nothing => files
                .wipe(id)
                .await
                .map_err(|error| LocalError::Storage(error.to_string()))?,
            // The member decides about it: it opens and is deleted like any
            // other once it is listed. The backup says what it is called and
            // whose it is; both have the same id, so the same owner.
            Leftover::Workspace => {
                let held = self.services.backup_keys.get(id).await.ok().flatten();
                workspace.last_backup_earlier_key = held.is_some_and(|held| held.key.id != key_id);
                workspaces.push(workspace);
                self.save_local_list(&workspaces).await?;
                return Err(LocalError::Found);
            }
            Leftover::Unreadable => return Err(LocalError::FilesUnreadable),
        }
        // The key first, as when a workspace is created; the restored file
        // is encrypted with it, never with the backup's.
        self.start_local(id).await?;
        if let Err(error) = files.import_copy(id, source, &key).await {
            // The import wipes what it made; the key goes too.
            self.abandon_start(id).await;
            return Err(copy_error(error));
        }
        workspaces.push(workspace.clone());
        if let Err(error) = self.save_local_list(&workspaces).await {
            self.abandon_start(id).await;
            return Err(error);
        }
        let _ = self.starting.end(id);
        // Later backups continue the same set under the same key, so the
        // recovery key the member kept still restores them.
        let _ = self
            .services
            .backup_keys
            .put(
                id,
                &crate::backup::StoredBackupKey {
                    key: crate::backup::BackupKey { id: key_id, key },
                    set_id: manifest.set_id,
                },
            )
            .await;
        Ok(workspace)
    }

    /// Writes a readable export of the open local workspace into
    /// `directory`: a zip with `objects.json` and one CSV file per object
    /// of the records that are not deleted. It is not encrypted; the shell
    /// says so and asks for the device's owner check first.
    pub async fn export_readable(
        &self,
        directory: &std::path::Path,
    ) -> Result<std::path::PathBuf, LocalError> {
        let open = self.local_open.lock().await;
        let workspace = self.open_entry(&open).await?;
        let bridge = self.bridge().ok_or(LocalError::NotOpen)?;
        let engine = bridge.host().engine().clone();
        let now = Utc::now();
        std::fs::create_dir_all(directory)
            .map_err(|error| LocalError::Storage(error.to_string()))?;
        let path = directory.join(format!("export-{}.zip", now.format("%Y%m%dT%H%M%S%3fZ")));
        crate::backup::write_readable(&engine, &workspace, &path, now).await?;
        Ok(path)
    }
}

/// A backup written by [`Controller::export_backup`]. Its `Debug` leaves
/// the recovery key out.
pub struct BackupExport {
    /// The backup file, in the directory given.
    pub path: PathBuf,
    /// The recovery key made with the workspace's first backup, to be shown
    /// once; `None` when the workspace already had one.
    pub recovery_key: Option<String>,
    /// The workspace it is of, when it was made, and the id of the key it
    /// was made under.
    workspace: Uuid,
    made_at: DateTime<Utc>,
    key_id: String,
}

impl fmt::Debug for BackupExport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BackupExport")
            .field("path", &self.path)
            .field(
                "recovery_key",
                &self.recovery_key.as_ref().map(|_| "(shown once)"),
            )
            .finish()
    }
}

/// What a backup holds besides the workspace, inside its encryption.
#[derive(Debug, Serialize, Deserialize)]
struct BackupManifest {
    format: u32,
    key_id: String,
    set_id: String,
    made_at: DateTime<Utc>,
    workspace: LocalWorkspace,
}

/// Where the marks of unfinished wipes are, below the replica's directory.
/// The shell lets it be written to while the phone is locked.
pub const WIPING_DIRECTORY: &str = "wiping";

/// The local workspaces' directory, inside the controller's.
const LOCAL_DIRECTORY: &str = "local";

/// Asks the workspace's change-log reader to report the member's changes
/// to the feed, after a sync step that may have made some. Asks made before
/// a read starts are answered by that one read.
#[derive(Clone, Default)]
struct LocalWrites(Arc<tokio::sync::Notify>);

impl LocalWrites {
    fn ask(&self) {
        self.0.notify_one();
    }
}

/// Reads the change log whenever asked, until stopped. It is one task the
/// workspace owns rather than one per step, so [`stop_worker`] stops it
/// before the storage goes: a read after the wipe would reopen the replica,
/// creating its file and key again.
async fn read_local_writes(
    tap: FeedTap,
    engine: ObjectService,
    reads: LocalWrites,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            biased;
            _ = stopped.wait_for(|stop| *stop) => return,
            () = reads.0.notified() => {}
        }
        if *stopped.borrow() {
            return;
        }
        if let Err(error) = tap.local_writes(&engine).await {
            tracing::warn!(%error, "the change log could not be read for the feed");
        }
    }
}

/// Rereads the lease until stopped, so the feed reports a replica that
/// locks while the app is open: time locks it, not a commit. A sync that
/// reopens it is reported by the engine at once.
async fn watch_lease(
    tap: FeedTap,
    engine: ObjectService,
    arrival: ArrivalService,
    activity: ActivityService,
    reminders: ReminderService,
    maps: MapService,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        if *stopped.borrow() {
            return;
        }
        // A lease that just locked empties what the phone watches, and
        // ends what its lock screen and its map show.
        arrival.ask();
        activity.ask();
        reminders.ask();
        maps.check();
        let wait = match tap.check_lease(&engine).await {
            Ok(lease) => lease
                .expires_at
                .filter(|_| !lease.locked)
                .and_then(|expires| (expires - Utc::now()).to_std().ok())
                .map_or(LEASE_EVERY, |left| {
                    // Just after it runs out, or sooner.
                    (left + Duration::from_secs(1)).min(LEASE_EVERY)
                }),
            Err(error) => {
                tracing::warn!(%error, "the lease could not be read for the feed");
                LEASE_EVERY
            }
        };
        tokio::select! {
            _ = stopped.wait_for(|stop| *stop) => return,
            () = tokio::time::sleep(wait) => {}
        }
    }
}

/// The replica's engine, acting as the member the profile describes, and
/// reporting what sync commits to the change feed.
fn replica_engine(
    store: Arc<dyn ObjectStore>,
    profile: &DeviceProfile,
    tap: &FeedTap,
) -> ObjectService {
    ObjectService::new(
        store,
        ObjectCaller::new(
            profile.workspace.id,
            profile.member.id,
            profile.member.permissions.clone(),
            profile.member.role_ids.clone(),
        ),
    )
    .with_replica()
    .with_client_ids()
    .with_replica_observer(Arc::new(tap.clone()))
}

fn bridge_for(
    engine: ObjectService,
    profile: &DeviceProfile,
    tap: &FeedTap,
    local: &LocalServices,
) -> Bridge {
    Bridge::new(
        DeviceHost::new(
            engine,
            Member {
                display_name: profile.member.display_name.clone(),
                email: profile.member.email.clone(),
                permissions: profile.member.permissions.clone(),
                roles: profile.member.roles.clone(),
            },
            Workspace {
                name: profile.workspace.name.clone(),
            },
        )
        .with_device(profile.device_id)
        .with_feed(tap.clone())
        .with_route_context(local.routes().clone()),
    )
}

/// Stops the workspace's sync worker before its storage goes: it finishes
/// a step in progress for up to [`SIGN_OUT_WAIT`], then is aborted, so it
/// cannot write the replica or store a token after the wipe. The worker
/// itself, wiping on the server's word, does not wait for itself.
async fn stop_worker(active: &mut Active) {
    let _ = active.stop.send(true);
    // A read in progress is cut off, and none starts after this: it would
    // reopen the replica the wipe deletes.
    if let Some(reader_task) = active.reader_task.take() {
        reader_task.abort();
        let _ = reader_task.await;
    }
    if let Some(lease_task) = active.lease_task.take() {
        lease_task.abort();
        let _ = lease_task.await;
    }
    if let Some(profile_task) = active.profile_task.take() {
        // It may be mid-request; nothing it holds outlives the wipe.
        profile_task.abort();
        let _ = profile_task.await;
    }
    // A wake in flight finishes its step, or is cut off, before the storage
    // it writes to is deleted.
    for mut wake in active.wakes.drain(..) {
        if tokio::time::timeout(SIGN_OUT_WAIT, &mut wake)
            .await
            .is_err()
        {
            wake.abort();
            let _ = wake.await;
        }
    }
    let Some(mut task) = active.task.take() else {
        return;
    };
    if tokio::task::try_id() == Some(task.id()) {
        return;
    }
    if tokio::time::timeout(SIGN_OUT_WAIT, &mut task)
        .await
        .is_err()
    {
        task.abort();
        let _ = task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_address_names_its_server_and_workspace() {
        let workspace = Uuid::now_v7();
        assert_eq!(
            parse_address(&format!(
                " https://limiara.example.com/workspaces/{workspace} "
            )),
            Ok(("https://limiara.example.com".into(), workspace))
        );
        assert_eq!(
            parse_address(&format!("http://localhost:8080/{workspace}?x=1")),
            Ok(("http://localhost:8080".into(), workspace))
        );
        assert_eq!(
            parse_address("https://limiara.example.com/workspaces/"),
            Err(SignInError::InvalidAddress)
        );
        assert_eq!(
            parse_address(&format!("limiara.example.com/{workspace}")),
            Err(SignInError::InvalidAddress)
        );
    }

    #[test]
    fn loopback_redirects_stay_on_loopback() {
        assert!(LoopbackRedirects::new("http://127.0.0.1:47185/callback").is_ok());
        assert!(LoopbackRedirects::new("http://[::1]:47185/callback").is_ok());
        assert!(LoopbackRedirects::new("http://localhost:47185/callback").is_err());
        assert!(LoopbackRedirects::new("http://192.168.1.2:47185/callback").is_err());
        assert!(LoopbackRedirects::new("https://127.0.0.1:47185/callback").is_err());
        assert!(LoopbackRedirects::new("http://127.0.0.1/callback").is_err());
    }

    #[tokio::test]
    async fn the_loopback_listener_returns_the_callback_only() {
        let port = {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe");
            probe.local_addr().expect("address").port()
        };
        let redirects = LoopbackRedirects::new(&format!("http://127.0.0.1:{port}/callback"))
            .expect("redirects");
        let pending = redirects.prepare().await.expect("listening");
        let send = move |target: &'static str| async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect");
            stream
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes())
                .await
                .expect("write");
            let mut response = String::new();
            stream.read_to_string(&mut response).await.expect("read");
            response
        };
        let client = tokio::spawn(async move {
            let favicon = send("/favicon.ico").await;
            let callback = send("/callback?code=abc&state=xyz").await;
            (favicon, callback)
        });
        let url = pending.await.expect("redirect");
        let (favicon, callback) = client.await.expect("client");
        assert!(favicon.starts_with("HTTP/1.1 404"));
        assert!(callback.starts_with("HTTP/1.1 200"));
        assert!(callback.contains("return to the Limiara app"));
        assert_eq!(url.path(), "/callback");
        assert_eq!(url.query(), Some("code=abc&state=xyz"));
    }

    /// Keys that say which workspaces hold one, so a test sees a key
    /// created again after a wipe destroyed it.
    #[derive(Default)]
    struct HeldKeys {
        inner: crate::MemoryKeys,
        held: Mutex<std::collections::BTreeSet<Uuid>>,
    }

    impl HeldKeys {
        fn holds(&self, workspace: Uuid) -> bool {
            self.held
                .lock()
                .map(|held| held.contains(&workspace))
                .unwrap_or(true)
        }
    }

    #[async_trait]
    impl DatabaseKeys for HeldKeys {
        async fn key(&self, tenant_id: Uuid) -> Result<crate::DatabaseKey, crate::KeyError> {
            if let Ok(mut held) = self.held.lock() {
                held.insert(tenant_id);
            }
            self.inner.key(tenant_id).await
        }

        async fn destroy(&self, tenant_id: Uuid) -> Result<(), crate::KeyError> {
            if let Ok(mut held) = self.held.lock() {
                held.remove(&tenant_id);
            }
            self.inner.destroy(tenant_id).await
        }
    }

    struct NoBrowser;

    impl Browser for NoBrowser {
        fn open(&self, _url: &str) -> Result<(), String> {
            Err("no browser in tests".into())
        }
    }

    /// A controller over a saved session for a server that cannot be
    /// reached, so the replica opens offline.
    async fn offline(
        directory: &std::path::Path,
        workspace: Uuid,
    ) -> (Arc<Controller>, Arc<HeldKeys>) {
        opened_on(directory, workspace, "http://127.0.0.1:1").await
    }

    /// A controller over a saved session for `server`, opened before any
    /// network.
    async fn opened_on(
        directory: &std::path::Path,
        workspace: Uuid,
        server: &str,
    ) -> (Arc<Controller>, Arc<HeldKeys>) {
        let vault = Arc::new(MemoryVault::default());
        vault
            .save(&StoredSession {
                server: server.into(),
                refresh_token: "refresh".into(),
                offline_limit_seconds: 3_600,
                profile: DeviceProfile {
                    device_id: Uuid::now_v7(),
                    member: ProfileMember {
                        id: Uuid::now_v7(),
                        display_name: "Ada Lovelace".into(),
                        email: None,
                        permissions: std::collections::BTreeSet::new(),
                        roles: std::collections::BTreeSet::new(),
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
            })
            .await
            .expect("saved");
        let keys = Arc::new(HeldKeys::default());
        let controller = Controller::new(
            directory,
            AppSettings {
                redirect_uri: "http://127.0.0.1:47185/callback".into(),
                device_name: "Test".into(),
                platform: "desktop".into(),
            },
            Services {
                vault,
                keys: keys.clone(),
                local_workspaces: Arc::new(MemoryLocalWorkspaces::default()),
                local_keys: Arc::new(MemoryLocalKeys::default()),
                backup_keys: Arc::new(crate::backup::MemoryBackupKeys::default()),
                backup_folders: Arc::new(crate::auto_backup::NoBackupFolders),
                browser: Arc::new(NoBrowser),
                redirects: Arc::new(
                    LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
                ),
            },
        );
        controller.resume().await;
        assert!(controller.bridge().is_some(), "the replica opens offline");
        assert!(keys.holds(workspace));
        (controller, keys)
    }

    /// A day the server refuses is shown as the problem, but the round
    /// counts as done: the five-minute retry would only read the reports
    /// again to send nothing.
    #[tokio::test]
    async fn a_refused_day_is_not_retried_soon() {
        use axum::http::StatusCode;
        let workspace = Uuid::now_v7();
        let app = axum::Router::new()
            .route(
                "/oauth/token",
                axum::routing::post(move || async move {
                    axum::Json(serde_json::json!({
                        "access_token": "access-1",
                        "refresh_token": "refresh-1",
                        "token_type": "Bearer",
                        "expires_in": 900,
                        "workspace_id": workspace,
                        "device_id": Uuid::now_v7(),
                        "offline_limit_seconds": 3_600,
                    }))
                }),
            )
            .route(
                "/api/v1/workspaces/:workspace/devices/current/energy",
                axum::routing::put(|| async {
                    (
                        StatusCode::BAD_REQUEST,
                        axum::Json(serde_json::json!({"code": "device.energy_day_invalid"})),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move { axum::serve(listener, app).await });

        struct OneDay;
        impl EnergyDays for OneDay {
            fn days(&self) -> Result<Vec<platform_sync::EnergyDay>, String> {
                Ok(vec![platform_sync::EnergyDay {
                    day: Utc::now().date_naive() - chrono::Duration::days(1),
                    app_version: "0.4.0".into(),
                    os_version: "18.2".into(),
                    model: "iPhone16,1".into(),
                    totals: platform_sync::EnergyTotals::default(),
                    actions: Vec::new(),
                }])
            }
        }
        let directory = tempfile::tempdir().expect("dir");
        let (controller, _) =
            opened_on(directory.path(), workspace, &format!("http://{address}")).await;
        controller.set_energy_days(Arc::new(OneDay));
        controller.set_energy_sharing(true).await.expect("on");
        controller.energy_settled().await;
        let status = controller.energy_sharing().await;
        assert_eq!(status.problem.as_deref(), Some("device.energy_day_invalid"));
        assert_eq!(status.sent_days, 1, "kept as settled");
        let failed = controller
            .energy_runtime
            .lock()
            .expect("runtime")
            .attempted
            .map(|(_, failed)| failed);
        assert_eq!(failed, Some(false), "not retried in five minutes");
        controller.shut_down().await;
    }

    /// A signed-out controller with no replica.
    fn signed_out_controller(directory: &std::path::Path) -> Arc<Controller> {
        Controller::new(
            directory,
            AppSettings {
                redirect_uri: "http://127.0.0.1:47185/callback".into(),
                device_name: "Test".into(),
                platform: "ios".into(),
            },
            Services {
                vault: Arc::new(MemoryVault::default()),
                keys: Arc::new(HeldKeys::default()),
                local_workspaces: Arc::new(MemoryLocalWorkspaces::default()),
                local_keys: Arc::new(MemoryLocalKeys::default()),
                backup_keys: Arc::new(crate::backup::MemoryBackupKeys::default()),
                backup_folders: Arc::new(crate::auto_backup::NoBackupFolders),
                browser: Arc::new(NoBrowser),
                redirects: Arc::new(
                    LoopbackRedirects::new("http://127.0.0.1:47185/callback").expect("loopback"),
                ),
            },
        )
    }

    /// A cancelled sign-in can still fail after the member opened a local
    /// workspace; its failure must not take the workspace's place.
    #[tokio::test]
    async fn a_stale_sign_in_cannot_close_a_local_workspace() {
        let directory = tempfile::tempdir().expect("dir");
        let controller = signed_out_controller(directory.path());
        controller
            .create_local("Notebook", "Ada")
            .await
            .expect("created");
        // An attempt numbered before the current one, and the current one
        // while no sign-in is under way.
        controller.sign_in_failed(0, "late".into()).await;
        let current = controller.sign_in_attempt.load(Ordering::SeqCst);
        controller.sign_in_failed(current, "late".into()).await;
        assert_eq!(controller.phase(), Phase::Local);
        assert!(controller.bridge().is_some());
        assert!(controller.local_open.lock().await.is_some());

        // And should the phase be lost all the same, sign-out still closes
        // the workspace, so the device is never stuck busy.
        controller.update(|status| *status = Status::default());
        controller.sign_out().await;
        assert!(controller.local_open.lock().await.is_none());
        assert!(controller.create_local("Another", "Ada").await.is_ok());
    }

    /// A backup copy a crash cut short, left under its temporary name in
    /// the backup scratch, is gone once the app starts again.
    #[tokio::test]
    async fn a_temporary_copy_left_by_a_crash_is_removed_at_start() {
        let directory = tempfile::tempdir().expect("dir");
        let export = backup_scratch(directory.path()).join("0123456789abcdef");
        std::fs::create_dir_all(&export).expect("scratch");
        let leftover = export.join(".backup.workspace-backup.partial");
        std::fs::write(&leftover, b"half a copy").expect("leftover");
        let _ = offline(directory.path(), Uuid::now_v7()).await;
        assert!(!leftover.exists());
    }

    /// What of the workspace is left on disk.
    fn files_of(directory: &std::path::Path, workspace: Uuid) -> Vec<String> {
        let workspace = workspace.as_hyphenated().to_string();
        std::fs::read_dir(directory)
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name.contains(&workspace))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A sync step asks for a change-log read just before the workspace
    /// closes, and another finishes as it closes and asks again: neither
    /// read may reopen the replica once its files and key are deleted.
    async fn no_read_outlives(close: impl AsyncFnOnce(&Arc<Controller>)) {
        let directory = tempfile::tempdir().expect("dir");
        let workspace = Uuid::now_v7();
        let (controller, keys) = offline(directory.path(), workspace).await;
        assert!(!files_of(directory.path(), workspace).is_empty());
        let reads = controller
            .active
            .lock()
            .await
            .as_ref()
            .expect("open")
            .reads
            .clone();
        // Pending: the reader has not run since.
        reads.ask();
        close(&controller).await;
        reads.ask();
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(controller.active.lock().await.is_none());
        assert_eq!(files_of(directory.path(), workspace), Vec::<String>::new());
        assert!(!keys.holds(workspace), "the key was created again");
    }

    /// Whoever took the workspace's engine before it closed (a request from
    /// the web view, the status) may ask it something once the files and
    /// the key are gone: it gets an error, and neither comes back.
    async fn nothing_kept_reopens(close: impl AsyncFnOnce(&Arc<Controller>)) {
        let directory = tempfile::tempdir().expect("dir");
        let workspace = Uuid::now_v7();
        let (controller, keys) = offline(directory.path(), workspace).await;
        let bridge = controller.bridge().expect("open");
        close(&controller).await;
        assert_eq!(controller.phase(), Phase::SignedOut);
        assert_eq!(files_of(directory.path(), workspace), Vec::<String>::new());
        assert!(bridge.host().engine().lease().await.is_err());
        assert!(bridge.host().engine().workspace_settings().await.is_err());
        assert_eq!(files_of(directory.path(), workspace), Vec::<String>::new());
        assert!(!keys.holds(workspace), "the key was created again");
    }

    #[tokio::test]
    async fn no_request_reopens_a_workspace_after_sign_out() {
        nothing_kept_reopens(async |controller| controller.sign_out().await).await;
    }

    #[tokio::test]
    async fn no_request_reopens_a_workspace_after_a_wipe() {
        nothing_kept_reopens(async |controller| {
            let generation = controller.generation.load(Ordering::SeqCst);
            controller.wipe(generation).await;
        })
        .await;
    }

    /// A sign-out and a wipe are marked before they wait for anything: the
    /// session is held here, which both need before they delete a file.
    #[tokio::test]
    async fn a_wipe_is_marked_before_it_waits() {
        for ordered in [false, true] {
            let directory = tempfile::tempdir().expect("dir");
            let workspace = Uuid::now_v7();
            let (controller, _keys) = offline(directory.path(), workspace).await;
            let sink = {
                let active = controller.active.lock().await;
                active.as_ref().expect("open").sink.clone()
            };
            let held = sink.stored.lock().await;
            let closing = {
                let controller = controller.clone();
                tokio::spawn(async move {
                    if ordered {
                        let generation = controller.generation.load(Ordering::SeqCst);
                        controller.wipe(generation).await;
                    } else {
                        controller.sign_out().await;
                    }
                })
            };
            let marked = tokio::time::timeout(Duration::from_secs(5), async {
                while !controller.wiping.holds(workspace).expect("looked") {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            });
            marked.await.expect("marked while it waits");
            assert_ne!(files_of(directory.path(), workspace), Vec::<String>::new());
            drop(held);
            closing.await.expect("closed");
            assert!(!controller.wiping.holds(workspace).expect("looked"));
        }
    }

    #[tokio::test]
    async fn no_change_log_read_reopens_a_workspace_after_sign_out() {
        no_read_outlives(async |controller| controller.sign_out().await).await;
    }

    #[tokio::test]
    async fn no_change_log_read_reopens_a_workspace_after_a_wipe() {
        no_read_outlives(async |controller| {
            let generation = controller.generation.load(Ordering::SeqCst);
            controller.wipe(generation).await;
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn no_change_log_read_reopens_a_workspace_on_many_threads() {
        no_read_outlives(async |controller| controller.sign_out().await).await;
    }
}
