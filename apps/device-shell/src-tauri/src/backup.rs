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
//! - `POST /api/device/local/restore` with `{"recovery_key"?, "retry"?}`:
//!   the system's file picker gives a copy of a backup, which is
//!   restored. When the device has no key for it, the copy is kept until
//!   a recovery key is sent with `"retry": true`, another file is picked,
//!   or `DELETE` forgets it.
//!
//! Every file is written by the shell, in a directory of its own that it
//! empties after: no path ever comes from the web view. The file picked
//! is the picker's own copy in the app's container, never the member's
//! original, which is only read.

use crate::local::{LocalRoutes, OwnerVerdict};
use async_trait::async_trait;
use http::{Method, Request, Response, StatusCode};
use platform_device::app::LocalError;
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

/// The platform's file sheets: the export sheet ("Save to Files", AirDrop
/// and the like) and the file picker.
#[async_trait]
pub trait Files: Send + Sync {
    /// Whether the device can show them.
    fn available(&self) -> bool;
    /// Offers `path` to the member through the export sheet.
    async fn share(&self, path: &Path) -> Shared;
    /// Asks the member to pick a backup file.
    async fn pick(&self) -> Picked;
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
pub(crate) const ROUTES: [&str; 4] = ["backup", "export", "recovery-key", "restore"];

/// What an export makes, before it is shared.
enum Made {
    Backup {
        path: PathBuf,
        recovery_key: Option<String>,
    },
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
            _ => crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        }
    }

    /// The open local workspace's name, for the owner check's reason.
    async fn open_name(&self) -> Result<String, Response<Vec<u8>>> {
        let status = self.controller.status().await;
        match (status.local_id, status.workspace) {
            (Some(_), Some(name)) => Ok(name),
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
                .map(|made| Made::Backup {
                    path: made.path,
                    recovery_key: made.recovery_key,
                })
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
            Made::Backup { path, recovery_key } => (path.clone(), recovery_key.clone()),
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
        match self.controller.new_recovery_key().await {
            Ok(recovery_key) => {
                crate::json_response(StatusCode::OK, &json!({ "recovery_key": recovery_key }))
            }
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
                    &json!({ "restored": { "id": workspace.id, "name": workspace.name } }),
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
    fn scratch_directory(&self) -> std::io::Result<PathBuf> {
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

fn remove_scratch(path: &Path) {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    if let Err(error) = removed {
        if error.kind() != std::io::ErrorKind::NotFound {
            eprintln!("an export's copy could not be deleted: {}", error.kind());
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
