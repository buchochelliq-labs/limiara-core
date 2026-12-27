//! Manual exports and restore of local workspaces (ADR 0024, "Export to
//! Files and backup to a folder", slice 2): the routes the app's bar and
//! the sign-in screen use, and the platform's file sheets behind them.
//!
//! - `POST /api/device/local/backup`: after the owner check, writes an
//!   encrypted backup of the open workspace and hands it to the system's
//!   export sheet. Until the workspace has a backup key it answers
//!   `local.recovery_key_first`: the app makes the key, and shows its
//!   recovery key, before the first backup.
//! - `POST /api/device/local/export`: after the owner check, writes the
//!   readable export (a zip of spreadsheets) and hands it to the sheet.
//! - `POST /api/device/local/recovery-key`: after the owner check, makes
//!   the backup key, or a new one, and answers its recovery key, once.
//!   With automatic backups on, one is made under the new key at once.
//! - `POST /api/device/local/restore` with `{"recovery_key"?, "retry"?}`:
//!   the system's file picker gives a copy of a backup, which is
//!   restored; the answer names the features that are off after it, as
//!   no backup holds them. When the device has no key for it, the copy is
//!   kept until
//!   a recovery key is sent with `"retry": true`, another file is picked,
//!   or `DELETE` forgets it.
//!
//! - `GET /api/device/local/backup-folder`: the open workspace's automatic
//!   backups: whether they are on, the folder's name, the last backup and
//!   the last failure.
//! - `POST /api/device/local/backup-folder`: after the owner check, the
//!   system's folder picker; the folder chosen gets a backup at once, and
//!   one each time the workspace changed and closes or the app goes to the
//!   background, and once a day while it stays open. Refused with
//!   `local.recovery_key_first` until the workspace has a backup key.
//! - `DELETE /api/device/local/backup-folder`: turns automatic backups
//!   off. The backups already in the folder stay.
//!
//! - `POST /api/device/local/backup-key-sharing`: after the owner check,
//!   keeps the open workspace's backup key in iCloud Keychain, so the
//!   member's other Apple devices restore its backups without the recovery
//!   key. Refused with `local.recovery_key_first` until the workspace has a
//!   backup key, and `local.key_sharing_unavailable` on a device without
//!   iCloud Keychain.
//! - `DELETE /api/device/local/backup-key-sharing`: removes it from iCloud
//!   Keychain. Both answer `{"key_sharing": bool}`.
//!
//! Every file is written by the shell, in a directory of its own that it
//! empties after: no path ever comes from the web view. The file picked
//! is the picker's own copy in the app's container, never the member's
//! original, which is only read.

use crate::local::{LocalRoutes, OwnerVerdict};
use async_trait::async_trait;
use http::{Method, Request, Response, StatusCode};
use platform_device::app::{BackupExport, LocalError};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// What the system's export sheet answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    /// The member saved or sent the file.
    Shared,
    /// The member closed the sheet.
    Cancelled,
    /// The sheet could not be shown, with the platform's reason.
    Unavailable(String),
}

/// What the system's file picker answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picked {
    /// A copy of the file the member picked, in the app's container. The
    /// shell deletes it once done.
    File(PathBuf),
    Cancelled,
    Unavailable(String),
}

/// What the system's folder picker answered.
#[derive(Clone, PartialEq, Eq)]
pub enum ChosenFolder {
    /// The member chose a folder: the platform's bookmark to it, which the
    /// shell never shows, and its name for display.
    Chosen {
        bookmark: Vec<u8>,
        name: String,
    },
    Cancelled,
    Unavailable(String),
}

/// The bookmark is never printed, only its length.
impl std::fmt::Debug for ChosenFolder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Chosen { bookmark, name } => formatter
                .debug_struct("Chosen")
                .field("bookmark", &format_args!("<{} bytes>", bookmark.len()))
                .field("name", name)
                .finish(),
            Self::Cancelled => formatter.write_str("Cancelled"),
            Self::Unavailable(detail) => {
                formatter.debug_tuple("Unavailable").field(detail).finish()
            }
        }
    }
}

/// The platform's file sheets: the export sheet ("Save to Files", AirDrop
/// and the like), the file picker and the folder picker.
#[async_trait]
pub trait Files: Send + Sync {
    /// Whether the device can show them.
    fn available(&self) -> bool;
    /// Offers `path` to the member through the export sheet.
    async fn share(&self, path: &Path) -> Shared;
    /// Asks the member to pick a backup file.
    async fn pick(&self) -> Picked;
    /// Asks the member to choose a folder for automatic backups. A device
    /// whose backups cannot go to a folder answers `Unavailable`.
    async fn choose_folder(&self) -> ChosenFolder {
        ChosenFolder::Unavailable("this device cannot back up to a folder".into())
    }
}

/// A device without file sheets: exports and restore are refused.
pub struct NoFiles;

#[async_trait]
impl Files for NoFiles {
    fn available(&self) -> bool {
        false
    }

    async fn share(&self, _path: &Path) -> Shared {
        Shared::Unavailable("this device has no export sheet".into())
    }

    async fn pick(&self) -> Picked {
        Picked::Unavailable("this device has no file picker".into())
    }
}

/// The routes' names under `/api/device/local/`.
pub(crate) const ROUTES: [&str; 6] = [
    "backup",
    "backup-folder",
    "backup-key-sharing",
    "export",
    "recovery-key",
    "restore",
];

/// What an export makes, before it is shared.
enum Made {
    Backup(BackupExport),
    Readable(PathBuf),
}

impl LocalRoutes<'_> {
    pub(crate) async fn files_route(
        &self,
        name: &str,
        request: Request<Vec<u8>>,
    ) -> Response<Vec<u8>> {
        let method = request.method().clone();
        match (name, method) {
            ("backup", Method::POST) => self.export(true).await,
            ("export", Method::POST) => self.export(false).await,
            ("recovery-key", Method::POST) => self.new_recovery_key().await,
            ("restore", Method::POST) => {
                let body: Value = serde_json::from_slice(request.body()).unwrap_or(Value::Null);
                self.restore(
                    body["recovery_key"].as_str(),
                    body["retry"].as_bool().unwrap_or(false),
                )
                .await
            }
            ("restore", Method::DELETE) => {
                self.files.forget_picked().await;
                crate::json_response(StatusCode::OK, &json!({}))
            }
            ("backup-folder", Method::GET) => self.backup_folder_status().await,
            ("backup-folder", Method::POST) => self.choose_backup_folder().await,
            ("backup-folder", Method::DELETE) => self.stop_backups().await,
            ("backup-key-sharing", Method::POST) => self.share_backup_key(true).await,
            ("backup-key-sharing", Method::DELETE) => self.share_backup_key(false).await,
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    /// The open local workspace's name, for the owner check's reason.
    async fn open_name(&self) -> Result<String, Response<Vec<u8>>> {
        self.open_workspace().await.map(|(_, name)| name)
    }

    /// The open local workspace's id and name.
    async fn open_workspace(&self) -> Result<(Uuid, String), Response<Vec<u8>>> {
        let status = self.controller.status().await;
        match (status.local_id, status.workspace) {
            (Some(id), Some(name)) => Ok((id, name)),
            _ => Err(local_problem(&LocalError::NotOpen)),
        }
    }

    /// Asks for the owner check, saying `action` and then the name, so no
    /// name can reword what is asked.
    async fn owner_passes(&self, action: &str, name: &str) -> Result<(), Response<Vec<u8>>> {
        match self.owner.verify(&format!("{action}: {name}")).await {
            OwnerVerdict::Passed => Ok(()),
            OwnerVerdict::Declined => Err(crate::problem(
                StatusCode::FORBIDDEN,
                "device.owner_check_declined",
                "nothing was done: the owner check did not pass",
            )),
            OwnerVerdict::Unavailable(detail) => Err(crate::problem(
                StatusCode::FORBIDDEN,
                "device.owner_check_unavailable",
                &format!("this needs the device's owner check: {detail}"),
            )),
        }
    }

    fn files_unavailable() -> Response<Vec<u8>> {
        crate::problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "device.files_unavailable",
            "this device cannot save or open files from the app",
        )
    }

    /// Makes a backup (`backup`) or the readable export, offers it through
    /// the export sheet, then deletes the app's copy.
    async fn export(&self, backup: bool) -> Response<Vec<u8>> {
        if !self.files.ports.available() {
            return Self::files_unavailable();
        }
        let name = match self.open_name().await {
            Ok(name) => name,
            Err(response) => return response,
        };
        let action = if backup {
            "Export an encrypted backup of this local workspace"
        } else {
            "Export this local workspace's records as readable spreadsheets"
        };
        // The first backup's key is made, and its recovery key shown,
        // before any backup: a key made here would be kept while its
        // recovery key waited for the export sheet to close, and a member
        // who left the app meanwhile would never see it.
        if backup {
            match self.controller.backup_key_id().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    return crate::problem(
                        StatusCode::CONFLICT,
                        "local.recovery_key_first",
                        "make this workspace's recovery key first, then export a backup",
                    )
                }
                Err(error) => return local_problem(&error),
            }
        }
        if let Err(response) = self.owner_passes(action, &name).await {
            return response;
        }
        let directory = match self.files.scratch_directory() {
            Ok(directory) => directory,
            Err(error) => return storage_problem(&error),
        };
        let made = if backup {
            self.controller
                .export_backup(&directory)
                .await
                .map(Made::Backup)
        } else {
            self.controller
                .export_readable(&directory)
                .await
                .map(Made::Readable)
        };
        let made = match made {
            Ok(made) => made,
            Err(error) => {
                remove_scratch(&directory);
                return local_problem(&error);
            }
        };
        let (path, recovery_key) = match &made {
            Made::Backup(made) => (made.path.clone(), made.recovery_key.clone()),
            Made::Readable(path) => (path.clone(), None),
        };
        let shared = self.files.ports.share(&path).await;
        // The app keeps no copy, whatever the sheet answered.
        remove_scratch(&directory);
        let (outcome, detail) = match shared {
            Shared::Shared => ("shared", None),
            Shared::Cancelled => ("cancelled", None),
            Shared::Unavailable(detail) => ("unavailable", Some(detail)),
        };
        // The app says when the last backup was made. The member has this
        // one whether or not that could be kept.
        if let (Made::Backup(made), "shared") = (&made, outcome) {
            let _ = self.controller.backup_saved(made).await;
        }
        // A recovery key made here is answered whatever the sheet did: the
        // key is kept, and later backups need it.
        crate::json_response(
            StatusCode::OK,
            &json!({
                "outcome": outcome,
                "detail": detail,
                "recovery_key": recovery_key,
            }),
        )
    }

    async fn new_recovery_key(&self) -> Response<Vec<u8>> {
        let name = match self.open_name().await {
            Ok(name) => name,
            Err(response) => return response,
        };
        if let Err(response) = self
            .owner_passes(
                "Make a new recovery key for this local workspace's backups",
                &name,
            )
            .await
        {
            return response;
        }
        match self.controller.replace_recovery_key().await {
            Ok((workspace, recovery_key)) => {
                // The last automatic backup needs the earlier key now. Not
                // asked for as a change is: one on its way under the earlier
                // key would swallow it. The answer does not wait for it.
                self.shell.controller.back_up_under_new_key(workspace);
                crate::json_response(StatusCode::OK, &json!({ "recovery_key": recovery_key }))
            }
            Err(error) => local_problem(&error),
        }
    }

    async fn backup_folder_status(&self) -> Response<Vec<u8>> {
        match self.controller.backup_status().await {
            Ok(status) => crate::json_response(StatusCode::OK, &json!({ "auto_backup": status })),
            Err(error) => local_problem(&error),
        }
    }

    /// Asks for the owner check, then the folder picker, and turns
    /// automatic backups on with the folder chosen, which gets a backup at
    /// once. Answers `{"outcome": "chosen" | "cancelled", "auto_backup"}`.
    async fn choose_backup_folder(&self) -> Response<Vec<u8>> {
        if !self.files.ports.available() {
            return Self::files_unavailable();
        }
        let name = match self.open_name().await {
            Ok(name) => name,
            Err(response) => return response,
        };
        // As with a manual backup, the recovery key is made and shown
        // first: an automatic backup never makes a key.
        match self.controller.backup_key_id().await {
            Ok(Some(_)) => {}
            Ok(None) => return local_problem(&LocalError::RecoveryKeyFirst),
            Err(error) => return local_problem(&error),
        }
        if let Err(response) = self
            .owner_passes(
                "Back up this local workspace automatically to a folder",
                &name,
            )
            .await
        {
            return response;
        }
        let (bookmark, folder_name) = match self.files.ports.choose_folder().await {
            ChosenFolder::Chosen { bookmark, name } => (bookmark, name),
            ChosenFolder::Cancelled => {
                return match self.controller.backup_status().await {
                    Ok(status) => crate::json_response(
                        StatusCode::OK,
                        &json!({ "outcome": "cancelled", "auto_backup": status }),
                    ),
                    Err(error) => local_problem(&error),
                }
            }
            ChosenFolder::Unavailable(detail) => {
                return crate::problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "device.files_unavailable",
                    &format!("the folder could not be chosen: {detail}"),
                )
            }
        };
        let folder = platform_device::auto_backup::BackupFolder::new(bookmark, &folder_name);
        match self.controller.choose_backup_folder(folder).await {
            Ok(status) => crate::json_response(
                StatusCode::OK,
                &json!({ "outcome": "chosen", "auto_backup": status }),
            ),
            Err(error) => local_problem(&error),
        }
    }

    /// Turns automatic backups off; what is in the folder stays. No owner
    /// check: nothing leaves the device.
    async fn stop_backups(&self) -> Response<Vec<u8>> {
        match self.controller.stop_backups().await {
            Ok(status) => crate::json_response(StatusCode::OK, &json!({ "auto_backup": status })),
            Err(error) => local_problem(&error),
        }
    }

    /// Keeps the open workspace's backup key where the member's other
    /// devices find it, after the owner check, or removes it from there,
    /// without one: removing it shares nothing.
    ///
    /// The controller is given the workspace the member was asked about,
    /// and refuses if another was opened while the owner check showed.
    async fn share_backup_key(&self, on: bool) -> Response<Vec<u8>> {
        let (id, name) = match self.open_workspace().await {
            Ok(open) => open,
            Err(response) => return response,
        };
        if on {
            // Asked before the owner check, so the member is not asked for
            // something the device then refuses.
            match self.controller.key_sharing().await {
                Ok(Some(_)) => {}
                Ok(None) => return local_problem(&LocalError::KeySharingUnavailable),
                Err(error) => return local_problem(&error),
            }
            match self.controller.backup_key_id().await {
                Ok(Some(_)) => {}
                Ok(None) => return local_problem(&LocalError::RecoveryKeyFirst),
                Err(error) => return local_problem(&error),
            }
            if let Err(response) = self
                .owner_passes(
                    "Keep this local workspace's backup key in iCloud Keychain",
                    &name,
                )
                .await
            {
                return response;
            }
        }
        match self.controller.share_backup_key(id, on).await {
            Ok(shared) => crate::json_response(StatusCode::OK, &json!({ "key_sharing": shared })),
            Err(error) => local_problem(&error),
        }
    }

    /// Restores a backup the member picks, or, with `retry`, the one
    /// picked before with the recovery key now given.
    async fn restore(&self, recovery_key: Option<&str>, retry: bool) -> Response<Vec<u8>> {
        if !self.files.ports.available() {
            return Self::files_unavailable();
        }
        // One restore at a time: the picked copy is held across the call.
        let mut picked = self.files.picked.lock().await;
        if !retry {
            if let Some(earlier) = picked.take() {
                remove_file(&earlier);
            }
            match self.files.ports.pick().await {
                Picked::File(path) => *picked = Some(path),
                Picked::Cancelled => {
                    return crate::json_response(StatusCode::OK, &json!({ "restored": null }))
                }
                Picked::Unavailable(detail) => {
                    return crate::problem(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "device.files_unavailable",
                        &format!("the file could not be opened: {detail}"),
                    )
                }
            }
        }
        let Some(path) = picked.clone() else {
            return crate::problem(
                StatusCode::CONFLICT,
                "device.no_backup_picked",
                "pick the backup file again",
            );
        };
        match self.controller.restore_backup(&path, recovery_key).await {
            Ok(workspace) => {
                remove_file(&path);
                *picked = None;
                self.changed();
                crate::json_response(
                    StatusCode::OK,
                    &json!({ "restored": {
                        "id": workspace.id,
                        "name": workspace.name,
                        "features_off": platform_device::plugins::objectless_off(
                            &workspace.enabled_plugins
                        ),
                    } }),
                )
            }
            // A key can still be typed, or typed again.
            Err(
                error @ (LocalError::RecoveryKeyNeeded
                | LocalError::RecoveryKeyInvalid
                | LocalError::NotABackup),
            ) => local_problem(&error),
            Err(error) => {
                remove_file(&path);
                *picked = None;
                if error == LocalError::Found {
                    // It is in the list again.
                    self.changed();
                }
                local_problem(&error)
            }
        }
    }
}

/// The shell's file state: the platform's sheets, where exports are
/// written, and the backup picked for a restore that waits for its key.
#[derive(Clone)]
pub struct FileState {
    pub(crate) ports: std::sync::Arc<dyn Files>,
    /// A directory of the app's own, emptied after each export.
    scratch: PathBuf,
    picked: std::sync::Arc<tokio::sync::Mutex<Option<PathBuf>>>,
}

impl FileState {
    /// No file sheets: exports and restore are refused, and nothing is
    /// written.
    pub fn none() -> Self {
        Self {
            ports: std::sync::Arc::new(NoFiles),
            scratch: std::env::temp_dir().join("limiara-exports"),
            picked: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    /// `scratch` is emptied now, so nothing an earlier run left behind
    /// (a readable export is not encrypted) outlives a restart. The
    /// directory itself stays, with the protection the platform gave it.
    pub fn new(ports: std::sync::Arc<dyn Files>, scratch: PathBuf) -> Self {
        if let Ok(entries) = std::fs::read_dir(&scratch) {
            for entry in entries.flatten() {
                remove_scratch(&entry.path());
            }
        }
        Self {
            ports,
            scratch,
            picked: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    /// A new, empty directory for one export.
    pub(crate) fn scratch_directory(&self) -> std::io::Result<PathBuf> {
        let directory = self.scratch.join(Uuid::new_v4().simple().to_string());
        std::fs::create_dir_all(&directory)?;
        Ok(directory)
    }

    /// Forgets a backup picked for a restore, and deletes the copy.
    pub(crate) async fn forget_picked(&self) {
        if let Some(path) = self.picked.lock().await.take() {
            remove_file(&path);
        }
    }

    /// Where exports are written.
    pub fn scratch(&self) -> &Path {
        &self.scratch
    }
}

pub(crate) fn remove_scratch(path: &Path) {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if let Err(error) = removed {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("a temporary copy could not be deleted: {}", error.kind());
        }
    }
}

fn remove_file(path: &Path) {
    if let Err(error) = std::fs::remove_file(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!(
                "a picked backup's copy could not be deleted: {}",
                error.kind()
            );
        }
    }
}

fn storage_problem(_error: &std::io::Error) -> Response<Vec<u8>> {
    local_problem(&LocalError::Storage(String::new()))
}

fn local_problem(error: &LocalError) -> Response<Vec<u8>> {
    crate::local::local_problem(error)
}
