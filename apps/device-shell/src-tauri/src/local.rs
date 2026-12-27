//! Local workspaces in the app (ADR 0024, "Standalone workspaces"): the
//! routes the sign-in screen and the app's bar use to list, create, open
//! and delete them, and the phone's own owner check that every delete
//! passes first.
//!
//! - `GET /api/device/local`: the list, whether this device can delete
//!   (it has an owner check), and why local workspaces are unavailable, if
//!   they are. Each says when its last backup was made, if the device
//!   knows of one.
//! - `POST /api/device/local` with `{"name", "owner_name"}`: creates one
//!   and opens it.
//! - `POST /api/device/local/{id}`: opens it.
//! - `DELETE /api/device/local/{id}`: asks for the owner check, then
//!   deletes it, files and key. The check runs here, natively, on every
//!   delete: nothing the web view sends can skip it.

use async_trait::async_trait;
use http::{Method, Request, Response, StatusCode};
use platform_device::app::{Controller, LocalError};
use serde_json::{json, Value};
use uuid::Uuid;

/// The routes' path.
pub const LOCAL_PATH: &str = "/api/device/local";
/// The open local workspace's plugins.
pub const PLUGINS_PATH: &str = "/api/device/local/plugins";

/// Why local workspaces are unavailable when the phone could not give
/// their directory complete file protection. The platform's answer is a
/// short code (the step that failed, and on a phone the protection classes
/// it found), shown so a member can report it; only the code's own
/// characters are kept, at most 80 of them.
pub fn unprotected_reason(platform: &str) -> String {
    let code: String = platform
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '=' | ',' | ':' | '-'))
        .take(80)
        .collect();
    if code.is_empty() {
        "this phone could not protect them; try again after unlocking it".to_owned()
    } else {
        format!("this phone could not protect them ({code}); try again after unlocking it")
    }
}

/// What the phone's owner check answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerVerdict {
    /// The owner passed Face ID, Touch ID or the passcode.
    Passed,
    /// The person cancelled or failed it.
    Declined,
    /// The device has no owner check to ask for (no passcode set, or a
    /// platform without one), with the platform's reason.
    Unavailable(String),
}

/// The platform's own owner check (Face ID, Touch ID or the passcode,
/// through the platform's prompt). It is never an app password.
#[async_trait]
pub trait OwnerCheck: Send + Sync {
    /// Whether the device can ask for one.
    async fn available(&self) -> bool;
    /// Asks the owner, saying `reason`.
    async fn verify(&self, reason: &str) -> OwnerVerdict;
}

/// A device without an owner check the app can ask for: deleting is
/// refused, never allowed without one.
pub struct NoOwnerCheck;

#[async_trait]
impl OwnerCheck for NoOwnerCheck {
    async fn available(&self) -> bool {
        false
    }

    async fn verify(&self, _reason: &str) -> OwnerVerdict {
        OwnerVerdict::Unavailable("this device offers no owner check to the app".into())
    }
}

/// The parts of the shell the routes need.
pub(crate) struct LocalRoutes<'a> {
    /// Answers the status after an action, as the session route does.
    pub shell: &'a crate::Shell,
    pub controller: &'a Controller,
    pub owner: &'a dyn OwnerCheck,
    /// The platform's file sheets, for exports and restore.
    pub files: &'a crate::backup::FileState,
    /// Why local workspaces cannot be used on this device, if so.
    pub unavailable: Option<String>,
    /// Told after a create or a delete.
    pub changed: Option<&'a (dyn Fn() + Send + Sync)>,
}

impl LocalRoutes<'_> {
    pub(crate) async fn respond(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let path = request.uri().path();
        if path == PLUGINS_PATH {
            return self.plugins(request).await;
        }
        let route = path
            .strip_prefix(LOCAL_PATH)
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|rest| crate::backup::ROUTES.contains(rest))
            .map(str::to_owned);
        if let Some(route) = route {
            if let Some(reason) = &self.unavailable {
                return crate::problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "device.local_unavailable",
                    reason,
                );
            }
            return self.files_route(&route, request).await;
        }
        let id = match path.strip_prefix(LOCAL_PATH) {
            Some("") => None,
            Some(rest) => match rest
                .strip_prefix('/')
                .and_then(|id| Uuid::parse_str(id).ok())
            {
                Some(id) => Some(id),
                None => return crate::plain(StatusCode::NOT_FOUND),
            },
            None => return crate::plain(StatusCode::NOT_FOUND),
        };
        let method = request.method().clone();
        if method == Method::GET && id.is_none() {
            return self.list().await;
        }
        if let Some(reason) = &self.unavailable {
            return crate::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "device.local_unavailable",
                reason,
            );
        }
        let outcome = match (method, id) {
            (Method::POST, None) => {
                let body: Value = serde_json::from_slice(request.body()).unwrap_or(Value::Null);
                // Without a choice, the workspace starts with every plugin the
                // app carries, like the demonstration; `[]` starts it empty.
                let plugins: Vec<String> = match &body["plugins"] {
                    Value::Null => platform_device::plugins::bundled_ids(),
                    Value::Array(plugins) => match plugins
                        .iter()
                        .map(|plugin| plugin.as_str().map(str::to_owned))
                        .collect::<Option<Vec<String>>>()
                    {
                        Some(plugins) => plugins,
                        None => return local_problem(&LocalError::UnknownPlugin),
                    },
                    _ => return local_problem(&LocalError::UnknownPlugin),
                };
                let created = self
                    .controller
                    .create_local_with(
                        body["name"].as_str().unwrap_or_default(),
                        body["owner_name"].as_str().unwrap_or_default(),
                        &plugins,
                    )
                    .await
                    .map(|_| ());
                if created.is_ok() {
                    self.changed();
                }
                created
            }
            (Method::POST, Some(id)) => self.controller.open_local(id).await,
            (Method::DELETE, Some(id)) => return self.delete(id).await,
            _ => return crate::plain(StatusCode::METHOD_NOT_ALLOWED),
        };
        match outcome {
            Ok(()) => self.status().await,
            Err(error) => local_problem(&error),
        }
    }

    /// `GET .../local/plugins` lists the plugins the app carries, with
    /// whether the open local workspace has each (`open: false` and none
    /// enabled while no workspace is open); `PUT` with
    /// `{"enabled": {"<plugin id>": true | false, ...}}` changes them.
    async fn plugins(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        if let Some(reason) = &self.unavailable {
            return crate::problem(
                StatusCode::SERVICE_UNAVAILABLE,
                "device.local_unavailable",
                reason,
            );
        }
        if request.method() == Method::PUT {
            let body: Value = serde_json::from_slice(request.body()).unwrap_or(Value::Null);
            let Some(enabled) = body["enabled"].as_object() else {
                return local_problem(&LocalError::UnknownPlugin);
            };
            let mut changes = Vec::new();
            for (plugin, value) in enabled {
                let Some(value) = value.as_bool() else {
                    return local_problem(&LocalError::UnknownPlugin);
                };
                changes.push((plugin.clone(), value));
            }
            if let Err(error) = self.controller.set_local_plugins(&changes).await {
                return local_problem(&error);
            }
            self.shell.back_up_after_change();
        } else if request.method() != Method::GET {
            return crate::plain(StatusCode::METHOD_NOT_ALLOWED);
        }
        match self.controller.local_plugins().await {
            Ok(plugins) => {
                crate::json_response(StatusCode::OK, &json!({"plugins": plugins, "open": true}))
            }
            // What a new workspace can start with, for the form that
            // creates one.
            Err(LocalError::NotOpen) => crate::json_response(
                StatusCode::OK,
                &json!({"plugins": platform_device::plugins::carried(), "open": false}),
            ),
            Err(error) => local_problem(&error),
        }
    }

    async fn list(&self) -> Response<Vec<u8>> {
        let workspaces = match self.controller.local_workspaces().await {
            Ok(workspaces) => workspaces,
            Err(error) => return local_problem(&error),
        };
        let listed: Vec<Value> = workspaces
            .iter()
            .map(|local| {
                json!({
                    "id": local.id,
                    "name": local.name,
                    "owner_name": local.owner_name,
                    "created_at": local.created_at,
                    "opened_at": local.opened_at,
                    "last_backup_at": local.last_backup_at(),
                    "last_backup_earlier_key": local.last_backup_needs_earlier_key(),
                })
            })
            .collect();
        crate::json_response(
            StatusCode::OK,
            &json!({
                "workspaces": listed,
                "can_delete": self.owner.available().await,
                // Exports and restore need the platform's file sheets, and
                // exports the owner check too.
                "can_export": self.files.ports.available(),
                "unavailable": self.unavailable,
            }),
        )
    }

    /// Deletes `id` once the owner passes the check, which runs here on
    /// every delete.
    async fn delete(&self, id: Uuid) -> Response<Vec<u8>> {
        let workspaces = match self.controller.local_workspaces().await {
            Ok(workspaces) => workspaces,
            Err(error) => return local_problem(&error),
        };
        let Some(workspace) = workspaces.iter().find(|local| local.id == id) else {
            return local_problem(&LocalError::NotFound);
        };
        // The name comes last, so no name can reword what is asked.
        let reason = format!(
            "Delete this local workspace and everything in it from this device: {}",
            workspace.name
        );
        match self.owner.verify(&reason).await {
            OwnerVerdict::Passed => {}
            OwnerVerdict::Declined => {
                return crate::problem(
                    StatusCode::FORBIDDEN,
                    "device.owner_check_declined",
                    "the workspace was kept: the owner check did not pass",
                )
            }
            OwnerVerdict::Unavailable(detail) => {
                return crate::problem(
                    StatusCode::FORBIDDEN,
                    "device.owner_check_unavailable",
                    &format!("deleting needs the device's owner check: {detail}"),
                )
            }
        }
        match self.controller.delete_local(id).await {
            Ok(()) => {
                self.changed();
                self.status().await
            }
            Err(error) => local_problem(&error),
        }
    }

    pub(crate) fn changed(&self) {
        if let Some(changed) = self.changed {
            changed();
        }
    }

    pub(crate) async fn status(&self) -> Response<Vec<u8>> {
        crate::json_response(StatusCode::OK, &self.shell.status().await)
    }
}

pub(crate) fn local_problem(error: &LocalError) -> Response<Vec<u8>> {
    let status = match error {
        LocalError::Busy | LocalError::Missing => StatusCode::CONFLICT,
        LocalError::InvalidName | LocalError::InvalidOwnerName => StatusCode::BAD_REQUEST,
        LocalError::NotFound => StatusCode::NOT_FOUND,
        LocalError::Storage(_) => StatusCode::SERVICE_UNAVAILABLE,
        LocalError::NotOpen
        | LocalError::AlreadyHere
        | LocalError::Found
        | LocalError::FilesUnreadable => StatusCode::CONFLICT,
        LocalError::RecoveryKeyInvalid => StatusCode::BAD_REQUEST,
        LocalError::RecoveryKeyNeeded | LocalError::NotABackup | LocalError::BackupTooNew => {
            StatusCode::UNPROCESSABLE_ENTITY
        }
        LocalError::UnknownPlugin => StatusCode::BAD_REQUEST,
        LocalError::PluginRefused => StatusCode::UNPROCESSABLE_ENTITY,
        LocalError::RecoveryKeyFirst => StatusCode::CONFLICT,
        LocalError::KeySharingUnavailable => StatusCode::SERVICE_UNAVAILABLE,
    };
    let detail = match error {
        // The storage error can name files; the member needs only this.
        LocalError::Storage(_) => "the device's storage is unavailable".to_owned(),
        other => other.to_string(),
    };
    crate::problem(status, error.code(), &detail)
}
