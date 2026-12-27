#![forbid(unsafe_code)]
//! The local command bridge (ADR 0024 §5): the workspace API's routes,
//! problem codes and JSON shapes, served in process over the engine on a
//! device. The app shell sends it the same requests it sends the server;
//! the native shell hands each one to [`Bridge::handle`] (from a custom URI
//! scheme, with no port and no network) and returns the response.
//!
//! The object routes are the server's own (`platform-objects-http`). The
//! bridge adds the three routes the shell needs before it reaches them, over
//! the device's own state: the signed-in member (`/api/v1/me`), the synced
//! workspace (`/api/v1/workspaces`) and its navigation
//! (`/api/v1/workspaces/{id}/ui/contributions`), with the dashboard cards
//! of its apps' Today homes answered by the engine
//! (`/api/v1/workspaces/{id}/dashboard-cards/{card}`). Its `users` and `roles`
//! routes, and the names in record responses, come from the offline
//! directory each sync takes (ADR 0024, "Offline directory").
//!
//! Every request runs as the member the device signed in as; requests for
//! any other workspace answer `404 workspace.not_found`, as the server does
//! for a workspace the caller is not a member of. The change stream is the
//! server's alone: the device follows it with the sync client, so the bridge
//! answers `404 resource.unavailable` there.
//!
//! Only the writes the sync loop takes to the server run on the device:
//! record changes. Definitions, validation rules, quick actions,
//! automations, object permissions, sharing, archiving (ADR 0035 G1),
//! saved reports and bulk jobs are made on the server, and the bridge answers `403 sync.server_only`
//! for them. Running a quick action is a record change (ADR 0032 §3), and
//! the replica lists the actions it took with its definitions.
//!
//! A standalone workspace lives only on the device (ADR 0024,
//! "Standalone workspaces"): its engine is the authority, run for a
//! device-local owner ([`DeviceHost::standalone`]), and the bridge serves
//! only the routes on its allow-list, reads included, answering
//! `403 local.unavailable` for every other request.
//!
//! Two shell services sit beside the routes for native plugins (ADR 0034
//! §9), behind local-only capabilities ([`capabilities`]): the replica
//! change feed ([`feed`]), which no route serves, and the current-route
//! context ([`route`]), which the web shell sets with
//! `POST /api/v1/workspaces/{id}/ui/route` when the contributions say the
//! host accepts it. The route message is the one device-local write; it
//! never reaches the server.

// Photos and signature fields are for development and tests until backups
// carry their files (ADR 0055, slices 4 and 5).
#[cfg(all(feature = "file-fields", not(debug_assertions)))]
compile_error!("`file-fields` is for development builds only: no released app may use it");

pub mod activity;
pub mod app;
pub mod arrival;
pub mod assistant;
pub mod auto_backup;
pub mod backup;
pub mod capabilities;
mod conflicts;
mod drafts;
pub mod energy_share;
pub mod feed;
mod file_saves;
mod file_sweep;
pub mod maps;
pub mod marks;
pub mod photos;
pub mod plugins;
pub mod positions;
mod recycle_bin;
pub mod reminders;
pub mod route;
mod unfinished;

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::{Extension, Path, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use platform_objects::{MutationSource, ObjectService, ReplicaDirectory};
use platform_objects_http::{name_users, referenced_users, Caller, ObjectsHost};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tower::ServiceExt;
use tower_http::request_id::{MakeRequestUuid, RequestId, SetRequestIdLayer};
use uuid::Uuid;

pub use file_saves::{FileOnItsWay, FilesOnTheirWay, RefusedFile, SignatureImages};
pub use platform_storage::files::FileProtection;
pub use platform_storage::keys::{DatabaseKey, DatabaseKeys, KeyError, MemoryKeys};

/// The device's workspace files, encrypted with SQLCipher under keys from
/// the platform keystore (ADR 0024, "Encryption at rest"). The app opens the
/// replica's store over them, and calls
/// [`SqliteTenantDatabases::wipe`](platform_storage::sqlite::SqliteTenantDatabases::wipe)
/// when it signs out or the server answers `auth.device_wipe_required`,
/// which deletes the files and destroys the key.
pub fn device_databases(
    directory: impl Into<std::path::PathBuf>,
    keys: Arc<dyn DatabaseKeys>,
) -> Arc<platform_storage::sqlite::SqliteTenantDatabases> {
    Arc::new(
        platform_storage::sqlite::SqliteTenantDatabases::new(
            directory,
            &positions::store::file_migrations(),
        )
        .with_keys(keys)
        .clearing_in_copies(positions::store::COPY_CLEARED_TABLES)
        .with_file_keys_in(platform_objects::store::sqlite::FILE_KEYS_TABLE)
        .clearing_in_restored(positions::store::RESTORE_CLEARED_TABLES),
    )
}

/// The largest request or response body the bridge carries: the server's
/// bulk upload limit.
pub const BODY_LIMIT: usize = 16 * 1_048_576;

/// The member the device signed in as, from the token response and the
/// server's `/me` (ADR 0029).
#[derive(Debug, Clone)]
pub struct Member {
    pub display_name: String,
    pub email: Option<String>,
    /// The member's system permissions in the workspace, as the engine's
    /// caller holds them.
    pub permissions: BTreeSet<String>,
    /// The member's role names, as the server lists them.
    pub roles: BTreeSet<String>,
}

/// The workspace the device syncs.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub name: String,
}

/// How the device holds a workspace, fixed when its host is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A replica of a server workspace: the server is the authority.
    Replica,
    /// A workspace that lives only on the device (ADR 0024, "Standalone
    /// workspaces"): its engine is the authority.
    Standalone,
}

impl Mode {
    /// The mode's name in `/api/v1/workspaces` and the UI contributions.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Replica => "replica",
            Mode::Standalone => "local",
        }
    }
}

/// The device-local owner of a standalone workspace, made on the device
/// when the workspace is created.
#[derive(Debug, Clone)]
pub struct LocalOwner {
    pub user_id: Uuid,
    pub display_name: String,
    /// The workspace's one role.
    pub role_id: Uuid,
}

/// The name of a standalone workspace's one role.
pub const OWNER_ROLE: &str = "Owner";

/// The system permissions a standalone workspace's owner holds: an
/// owner's on a server. Only [`DeviceHost::standalone`] gives them.
const OWNER_PERMISSIONS: [&str; 8] = [
    platform_objects::WORKSPACE_SETTINGS_MANAGE_PERMISSION,
    platform_objects::MAPS_SETTINGS_MANAGE_PERMISSION,
    platform_objects::CONTACTS_EXPORT_MANAGE_PERMISSION,
    platform_objects::OBJECTS_MANAGE_PERMISSION,
    platform_objects::RECORDS_VIEW_ALL_PERMISSION,
    platform_objects::RECORDS_MODIFY_ALL_PERMISSION,
    platform_objects::RECORDS_TRANSFER_PERMISSION,
    platform_objects::REPORTS_MANAGE_PERMISSION,
];

#[derive(Clone)]
struct Inner {
    mode: Mode,
    engine: ObjectService,
    caller: Caller,
    member: Member,
    workspace: Workspace,
    /// Where the member's writes are reported to the change feed.
    feed: Option<feed::FeedTap>,
    /// Where the web shell's route messages go.
    routes: Option<route::RouteContext>,
    /// A standalone workspace's one role.
    owner_role: Option<Uuid>,
    /// The carried plugins without objects the standalone workspace enabled
    /// (ADR 0047 §10), kept by the app and changed while it is open.
    objectless_plugins: Arc<std::sync::RwLock<Vec<String>>>,
    /// What the member's own emptying of a local workspace's bin gives way
    /// to.
    closing: Option<Closing>,
    /// The files a local workspace's records hold (ADR 0055).
    files: Option<Arc<file_saves::WorkspaceFiles>>,
}

/// An [`ObjectsHost`] over the device's replica: every request gets the
/// engine the app built for the signed-in member.
#[derive(Clone)]
pub struct DeviceHost(Arc<Inner>);

impl DeviceHost {
    /// `engine` is the device's replica engine, built for the signed-in
    /// member with their permissions and roles (`with_replica`,
    /// `with_client_ids`); the member's permissions are the ones it holds.
    pub fn new(engine: ObjectService, member: Member, workspace: Workspace) -> Self {
        let caller = Caller {
            tenant_id: engine.caller().tenant_id(),
            user_id: engine.caller().user_id(),
            permissions: member.permissions.clone(),
            // Every change made through the bridge is the device's own
            // (#233); `with_device` names it once the device is signed in.
            source: MutationSource::device(None),
            // Each request's own (see `boundary`).
            language: None,
        };
        Self(Arc::new(Inner {
            mode: Mode::Replica,
            engine,
            caller,
            member,
            workspace,
            feed: None,
            routes: None,
            owner_role: None,
            objectless_plugins: Arc::default(),
            closing: None,
            files: None,
        }))
    }

    /// The host of a standalone workspace over `store`, for its owner
    /// (ADR 0024, "Standalone workspaces"). The engine is the authority, as
    /// a server's is, so it is not a replica; it assigns record ids from the
    /// device range (ADR 0031), which a published workspace keeps. The
    /// owner holds an owner's permissions, given here and nowhere else.
    pub fn standalone(
        store: Arc<dyn platform_objects::ObjectStore>,
        workspace_id: Uuid,
        owner: LocalOwner,
        workspace: Workspace,
    ) -> Self {
        Self::standalone_with_clock(
            store,
            workspace_id,
            owner,
            workspace,
            Arc::new(platform_objects::SystemWallClock),
        )
    }

    /// [`standalone`](Self::standalone), reading `clock` for the times its
    /// changes are stamped with and for when its recycle bins are emptied
    /// (ADR 0055 §5).
    pub fn standalone_with_clock(
        store: Arc<dyn platform_objects::ObjectStore>,
        workspace_id: Uuid,
        owner: LocalOwner,
        workspace: Workspace,
        clock: Arc<dyn platform_objects::WallClock>,
    ) -> Self {
        let permissions: BTreeSet<String> =
            OWNER_PERMISSIONS.iter().map(|p| (*p).to_owned()).collect();
        let engine = ObjectService::new(
            store,
            platform_objects::ObjectCaller::new(
                workspace_id,
                owner.user_id,
                permissions.clone(),
                vec![owner.role_id],
            )
            // Whoever holds the phone is its one member, and no token
            // reaches this engine.
            .in_person(),
        )
        .with_client_ids()
        .with_own_recycle_bin(clock);
        // Development builds alone: see the feature in Cargo.toml.
        #[cfg(feature = "file-fields")]
        let engine = engine.with_file_fields();
        let mut host = Self::new(
            engine,
            Member {
                display_name: owner.display_name,
                email: None,
                permissions,
                roles: BTreeSet::from([OWNER_ROLE.to_owned()]),
            },
            workspace,
        );
        let inner = Arc::make_mut(&mut host.0);
        inner.mode = Mode::Standalone;
        inner.owner_role = Some(owner.role_id);
        host
    }

    /// Shares the app's list of the carried plugins without objects that the
    /// standalone workspace enabled, whose themes it offers (ADR 0047 §10).
    pub fn with_objectless_plugins(mut self, enabled: Arc<std::sync::RwLock<Vec<String>>>) -> Self {
        Arc::make_mut(&mut self.0).objectless_plugins = enabled;
        self
    }

    /// Has the member's own emptying of the bin give way to what waits to
    /// lock, close or delete the workspace, as the app's purge does.
    pub(crate) fn with_closing(mut self, closing: Closing) -> Self {
        Arc::make_mut(&mut self.0).closing = Some(closing);
        self
    }

    /// Serves the files the local workspace's records hold.
    pub(crate) fn with_files(mut self, files: file_saves::WorkspaceFiles) -> Self {
        Arc::make_mut(&mut self.0).files = Some(Arc::new(files));
        self
    }

    /// Whether this workspace keeps the files of its records.
    pub(crate) fn keeps_files(&self) -> bool {
        self.0.files.is_some() && self.0.mode == Mode::Standalone
    }

    /// How the device holds this workspace.
    pub fn mode(&self) -> Mode {
        self.0.mode
    }

    /// Reports the member's writes through the bridge to the replica change
    /// feed (ADR 0034 §9). A standalone workspace grants no capability
    /// that reaches records (ADR 0054 §2), so it is left without one.
    pub fn with_feed(mut self, tap: feed::FeedTap) -> Self {
        if self.0.mode == Mode::Replica {
            Arc::make_mut(&mut self.0).feed = Some(tap);
        }
        self
    }

    /// Accepts the web shell's route messages into `routes` (ADR 0034 §9),
    /// and says so in the UI contributions. Not for a standalone workspace,
    /// which grants no capability that reaches records (ADR 0054 §2).
    pub fn with_route_context(mut self, routes: route::RouteContext) -> Self {
        if self.0.mode == Mode::Replica {
            Arc::make_mut(&mut self.0).routes = Some(routes);
        }
        self
    }

    /// The replica engine the bridge answers from.
    pub fn engine(&self) -> &ObjectService {
        &self.0.engine
    }

    /// The engine, giving labels in the language the request asks for.
    pub(crate) fn speaking(&self, caller: &Caller) -> ObjectService {
        self.0.engine.clone().speaking(caller.language)
    }

    /// Names the signed-in device, as the server's token response did, as
    /// the source of the changes made through the bridge.
    pub fn with_device(mut self, device: Uuid) -> Self {
        Arc::make_mut(&mut self.0).caller.source = MutationSource::device(Some(device));
        self
    }

    /// The caller every request runs as.
    pub fn caller(&self) -> &Caller {
        &self.0.caller
    }

    /// The host the assistant bridge writes through (ADR 0034 §6): the same
    /// member and replica, with the assistant as the source of its changes
    /// and an engine that marks them for the push. It takes no route
    /// messages. Only [`assistant`] builds one; no route or Tauri command
    /// reaches it.
    pub(crate) fn for_assistant(&self, marker: platform_objects::AssistantMarker) -> Self {
        let mut inner = (*self.0).clone();
        inner.caller.source = MutationSource::assistant(marker.assistant);
        inner.engine = inner.engine.clone().with_assistant_marker(marker);
        inner.routes = None;
        Self(Arc::new(inner))
    }

    fn me(&self) -> BTreeMap<Uuid, String> {
        BTreeMap::from([(self.0.caller.user_id, self.0.member.display_name.clone())])
    }

    /// The members and roles the last sync took (ADR 0024, "Offline
    /// directory"), with the signed-in member always present.
    /// A locked replica (ADR 0024 §4) answers nothing until the device
    /// reaches the server again.
    async fn unlocked(&self) -> Result<(), Response> {
        match self.0.engine.lease().await {
            Ok(lease) if lease.locked => Err(problem(
                StatusCode::CONFLICT,
                "sync.lease_expired",
                "the device must reach the server before this workspace opens again",
            )),
            Ok(_) => Ok(()),
            Err(_) => Err(offline()),
        }
    }

    async fn directory(&self) -> Result<ReplicaDirectory, Response> {
        // A standalone workspace has one member and one role.
        if let (Mode::Standalone, Some(role)) = (self.0.mode, self.0.owner_role) {
            return Ok(ReplicaDirectory {
                members: self.me(),
                roles: BTreeMap::from([(role, OWNER_ROLE.to_owned())]),
            });
        }
        // A locked replica shows the member nothing, its directory included.
        self.unlocked().await?;
        let mut directory = self.0.engine.directory().await.map_err(|_| offline())?;
        directory
            .members
            .entry(self.0.caller.user_id)
            .or_insert_with(|| self.0.member.display_name.clone());
        Ok(directory)
    }
}

#[async_trait]
impl ObjectsHost for DeviceHost {
    async fn engine(&self, caller: &Caller) -> Result<ObjectService, Response> {
        if caller.tenant_id != self.0.caller.tenant_id || caller.user_id != self.0.caller.user_id {
            return Err(workspace_not_found());
        }
        Ok(self.0.engine.clone())
    }

    /// Names from the offline directory; without one, the member's own.
    async fn name_users(&self, _tenant_id: Uuid, value: &mut Value) {
        let names = match self.directory().await {
            Ok(directory) => directory.members,
            Err(_) => self.me(),
        };
        if referenced_users(value)
            .iter()
            .any(|user| names.contains_key(user))
        {
            name_users(value, &names);
        }
    }

    async fn workspace_roles(&self, _tenant_id: Uuid) -> Result<BTreeMap<Uuid, String>, Response> {
        Ok(self.directory().await?.roles)
    }

    async fn member_names(&self, _tenant_id: Uuid, users: &[Uuid]) -> BTreeMap<Uuid, String> {
        let mut names = match self.directory().await {
            Ok(directory) => directory.members,
            Err(_) => self.me(),
        };
        names.retain(|user, _| users.contains(user));
        names
    }

    /// Whether the last sync listed them; someone the server has since
    /// added shows up after the next.
    async fn is_member(&self, _tenant_id: Uuid, user_id: Uuid) -> Result<bool, Response> {
        Ok(self.directory().await?.members.contains_key(&user_id))
    }

    /// The workspace's name, as the device holds it.
    async fn workspace_name(&self, _tenant_id: Uuid) -> Option<String> {
        Some(self.0.workspace.name.clone())
    }

    /// A device's bridge is no sync server: its change feed names no
    /// access version.
    fn sends_access_version(&self) -> bool {
        false
    }

    /// Only a local workspace keeps files; a signed-in one gets them with the
    /// server's (ADR 0055 §11).
    fn files(&self) -> Option<Arc<dyn platform_objects_http::FileKeeper>> {
        let files = self
            .0
            .files
            .as_ref()
            .filter(|_| self.0.mode == Mode::Standalone)?;
        Some(files.clone())
    }

    /// A replica holds what the sync brought, not every record.
    fn holds_part_of_the_workspace(&self) -> bool {
        self.0.mode == Mode::Replica
    }
}

fn problem(status: StatusCode, code: &str, detail: &str) -> Response {
    (
        status,
        Json(json!({
            "type": "about:blank",
            "title": status.canonical_reason().unwrap_or("error"),
            "status": status.as_u16(),
            "code": code,
            "detail": detail,
        })),
    )
        .into_response()
}

fn workspace_not_found() -> Response {
    problem(
        StatusCode::NOT_FOUND,
        "workspace.not_found",
        "workspace not found",
    )
}

/// The replica could not be read, answered as the server does when it is
/// unavailable, so the shell shows the same state.
fn offline() -> Response {
    problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "platform.unavailable",
        "the service is temporarily unavailable",
    )
}

/// The workspace id in a `/api/v1/workspaces/{id}/...` path.
fn path_workspace(path: &str) -> Option<&str> {
    path.strip_prefix("/api/v1/workspaces/")?.split('/').next()
}

/// Whether a request is a read, or a write the sync loop takes to the
/// server: record changes, which the push queue sends as composite
/// operations (create, update, delete, undelete, owner change). Every other
/// write (definitions, validation rules, automations, object permissions,
/// sharing, archiving, saved reports, bulk jobs) is the server's to make: on the
/// device it would succeed locally, never reach the server, and be
/// overwritten by the next definitions refresh.
fn reaches_the_server(method: &Method, path: &str) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        // The questions before emptying the bin and before deleting a field:
        // only the server's count is the workspace's, and only it may do
        // either (ADR 0056 §8, ADR 0055 §5).
        return !path.ends_with("/recycle-bin/empty") && !path.ends_with("/delete/preview");
    }
    let Some(rest) = path
        .strip_prefix("/api/v1/workspaces/")
        .and_then(|rest| rest.split_once('/'))
        .map(|(_, rest)| rest)
    else {
        return false;
    };
    let segments: Vec<&str> = rest.split('/').collect();
    match (method, segments.as_slice()) {
        // Record operations, run here and pushed by the sync loop.
        (&Method::POST, ["composite"])
        | (&Method::POST, ["objects", _, "records"])
        | (&Method::PATCH | &Method::DELETE, ["objects", _, "records", _])
        | (&Method::POST, ["objects", _, "records", _, "undelete" | "owner"]) => true,
        // A save to the phone's Contacts (ADR 0052 §4), kept here and sent
        // by the sync loop to be audited on the server.
        (&Method::POST, ["objects", _, "records", _, "device-contacts-exports"]) => true,
        // A quick action run on a record: an update, run here as the
        // member and pushed by the sync loop like any other.
        (&Method::POST, ["objects", _, "records", _, "quick-actions", _]) => true,
        // A read with a body: which held records the member may no longer see.
        (&Method::POST, ["sync", "revocations"]) => true,
        // Settling a held conflict (ADR 0036 slice 2) is a record change the
        // sync loop pushes; dismissing one on a record no longer available
        // stays on the device.
        (&Method::POST, ["sync", "conflicts", _, _, "settle"])
        | (&Method::DELETE, ["sync", "conflicts", _, _]) => true,
        // A read with a body: a typed value checked as a save would check
        // it, against the replica's definitions.
        (&Method::POST, ["objects", _, "fields", _, "check"]) => true,
        // The web shell's route message, kept on the device (ADR 0034 §9).
        (&Method::POST, ["ui", "route"]) => true,
        // The member's appearance, kept here and sent by the sync loop
        // (ADR 0047 §8).
        (&Method::PUT, ["me", "appearance"]) => true,
        // The member's record drafts, kept here and never sent: they are
        // not record changes (ADR 0036 §10).
        (&Method::PUT | &Method::DELETE, ["drafts", _])
        | (&Method::DELETE, ["drafts"])
        | (&Method::POST, ["drafts", "sweep" | "notices"]) => true,
        _ => false,
    }
}

/// The names under `objects/` that are routes of their own, not objects.
const OBJECTS_ROUTES: [&str; 4] = [
    "draft-settings",
    "workspace-settings",
    "assistant-policy",
    "changes",
];

/// Whether a standalone workspace serves a request (ADR 0024, "Standalone
/// workspaces"): an allow-list of method and route pairs, reads included,
/// so a route not listed here (one added later included) is refused. The
/// first slice serves the shell's own routes, defining objects, fields and
/// validation rules, and records with their history, related lists and
/// search.
fn standalone_serves(method: &Method, path: &str) -> bool {
    let read = matches!(*method, Method::GET | Method::HEAD);
    if path == "/api/v1/me" || path == "/api/v1/workspaces" {
        return read;
    }
    let Some(rest) = path
        .strip_prefix("/api/v1/workspaces/")
        .and_then(|rest| rest.split_once('/'))
        .map(|(_, rest)| rest)
    else {
        return false;
    };
    let segments: Vec<&str> = rest.split('/').collect();
    let object = |name: &str| !OBJECTS_ROUTES.contains(&name);
    let (get, post, patch, delete) = (
        read,
        *method == Method::POST,
        *method == Method::PATCH,
        *method == Method::DELETE,
    );
    match segments.as_slice() {
        ["ui", "contributions"]
        | ["dashboard-cards", _]
        | ["users"]
        | ["users", _]
        | ["roles"]
        | ["search"]
        | ["query"] => get,
        ["objects"] => get || post,
        // The member's own arrangement of an app's Today (ADR 0048 §10,
        // slice 1), kept in the workspace's file.
        ["apps", _, "layout"] => get || *method == Method::PUT || delete,
        // The owner's record drafts (ADR 0036 §10), kept in the file.
        ["drafts"] => get || delete,
        ["drafts", "sweep"] => post,
        ["drafts", "notices"] => get || post,
        ["drafts", _] => get || *method == Method::PUT || delete,
        // When its recycle bins start being emptied, and the page's word
        // that the member was told (ADR 0055 §5).
        ["recycle-bin"] => get,
        ["recycle-bin", "told"] => post,
        // The workspace's one recycle bin (ADR 0056).
        ["recycle-bin", "records" | "types"] => get,
        // Deleting for good and emptying it, by its one member.
        ["recycle-bin", "delete"] | ["recycle-bin", "delete", "preview"] => post,
        ["recycle-bin", "empty"] => get || post,
        // The member's own widgets on an app's Today (ADR 0048 §10, slice
        // 1), kept in the workspace's file.
        ["apps", _, "widgets"] => get || post,
        ["apps", _, "widgets", _] => *method == Method::PUT || delete,
        // Several record changes at once, all or none: how a guided create
        // makes its records (ADR 0046).
        ["composite"] => post,
        // The workspace's time zone (ADR 0045 E2), default theme (ADR
        // 0047 §8) and address lookup (ADR 0046 §4.3) are its own to
        // choose.
        ["objects", "workspace-settings"] => get || *method == Method::PUT,
        // How long its record drafts, kept in the file, last (ADR 0036
        // §10).
        ["objects", "draft-settings"] => get || *method == Method::PUT,
        ["objects", name] if object(name) => get || patch || delete,
        ["objects", name, "fields"] if object(name) => post,
        ["objects", name, "fields", _] if object(name) => patch || delete,
        // What the member is told before they delete a field (ADR 0055 §5).
        ["objects", name, "fields", _, "delete", "preview"] if object(name) => get,
        ["objects", name, "fields", _, "candidates"] if object(name) => get,
        // A typed value checked as a save would check it; nothing is saved.
        ["objects", name, "fields", _, "check"] if object(name) => post,
        ["objects", name, "validation-rules"] if object(name) => get || post,
        ["objects", name, "validation-rules", _] if object(name) => patch || delete,
        ["objects", name, "records"] if object(name) => get || post,
        ["objects", name, "records", _] if object(name) => get || patch || delete,
        ["objects", name, "records", _, "undelete"] if object(name) => post,
        // Who its Call button dials (ADR 0041 §8).
        ["objects", name, "records", _, "call"] if object(name) => get,
        // Archiving (ADR 0035 G1): the file is the authority here, as a
        // server's is, so the engine makes the change itself.
        ["objects", name, "records", _, "archive" | "unarchive"] if object(name) => post,
        // The files in a record's fields (ADR 0055 §§5 and 7).
        ["objects", name, "records", _, "files", _] if object(name) => post,
        ["objects", name, "records", _, "files", _, _] if object(name) => get,
        ["objects", name, "records", _, "files", _, "removed", _] if object(name) => get || delete,
        ["objects", name, "records", _, "files", _, "removed", _, "restore"] if object(name) => {
            post
        }
        // A save to the phone's Contacts (ADR 0052 §4), audited in the
        // workspace's own trail under the same rules as on a server.
        ["objects", name, "records", _, "device-contacts-exports"] if object(name) => post,
        // Quick actions (ADR 0041): what a record page offers, which the
        // engine decides for the member as on a server, running one, and
        // the owner's own definitions.
        ["objects", name, "quick-actions"] if object(name) => get || post,
        ["objects", name, "quick-actions", _] if object(name) => patch || delete,
        ["objects", name, "records", _, "quick-actions", _] if object(name) => post,
        // The message an action prepares for the member to send from
        // their own phone (ADR 0041 §9), written here as the member, and
        // the workspace's own template for it.
        ["objects", name, "records", _, "quick-actions", _, "message"] if object(name) => get,
        ["objects", name, "action-messages"] if object(name) => get,
        ["objects", name, "action-messages", _] if object(name) => *method == Method::PUT,
        // What a text would write, with sample details; nothing is saved.
        ["objects", name, "action-messages", _, "preview"] if object(name) => post,
        ["objects", name, "records", _, "related"]
        | ["objects", name, "records", _, "related", _, _]
        | ["objects", name, "records", _, "timeline" | "history" | "activity"]
            if object(name) =>
        {
            get
        }
        _ => false,
    }
}

fn local_unavailable() -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "local.unavailable",
        "this is not available in a local workspace",
    )
}

fn server_only() -> Response {
    problem(
        StatusCode::FORBIDDEN,
        "sync.server_only",
        "this change is made on the server; it is not available on a synced device",
    )
}

/// The engine's permissions for changes only the server makes; the device
/// leaves them out of its contributions so the shell hides those actions.
const SERVER_ONLY_PERMISSIONS: [&str; 5] = [
    platform_objects::WORKSPACE_SETTINGS_MANAGE_PERMISSION,
    platform_objects::MAPS_SETTINGS_MANAGE_PERMISSION,
    platform_objects::CONTACTS_EXPORT_MANAGE_PERMISSION,
    platform_objects::OBJECTS_MANAGE_PERMISSION,
    platform_objects::REPORTS_MANAGE_PERMISSION,
];

/// The bridge's counterpart of the server's workspace boundary: requests
/// for the synced workspace run as the signed-in member; others are
/// concealed.
async fn boundary(State(host): State<DeviceHost>, mut request: Request, next: Next) -> Response {
    let path = request.uri().path();
    if let Some(workspace) = path_workspace(path) {
        if Uuid::parse_str(workspace).ok() != Some(host.caller().tenant_id) {
            return workspace_not_found();
        }
    }
    match host.0.mode {
        Mode::Standalone => {
            if !standalone_serves(request.method(), path) {
                return local_unavailable();
            }
        }
        Mode::Replica => {
            if path.ends_with("/objects/changes/stream") {
                return problem(
                    StatusCode::NOT_FOUND,
                    "resource.unavailable",
                    "the requested resource is unavailable",
                );
            }
            if !reaches_the_server(request.method(), path) {
                return server_only();
            }
        }
    }
    // The language the shell shows, so it changes with no sync (ADR 0042).
    let language = platform_objects_http::request_language(request.headers());
    request.extensions_mut().insert(Caller {
        language,
        ..host.caller().clone()
    });
    let mut response = next.run(request).await;
    platform_objects_http::mark_language(response.headers_mut(), language);
    response
}

async fn me(State(host): State<DeviceHost>) -> Json<Value> {
    Json(json!({
        "user": {
            "id": host.0.caller.user_id,
            "display_name": host.0.member.display_name,
            "email": host.0.member.email,
        },
        // The device has no browser session; its access token is its own.
        "session_id": Value::Null,
    }))
}

/// `GET .../users` from the offline directory, as the server lists them for
/// owner and share pickers. Reporting lines and member management are the
/// server's.
async fn users(State(host): State<DeviceHost>) -> Response {
    match host.directory().await {
        Ok(directory) => Json(json!({
            "data": directory
                .members
                .iter()
                .map(|(id, name)| json!({"id": id, "name": name, "manager_id": Value::Null}))
                .collect::<Vec<_>>(),
            "can_manage": false,
        }))
        .into_response(),
        Err(response) => response,
    }
}

/// `GET .../users/{id}`: a member's user record from the offline directory,
/// which `owner`, `created_by` and `updated_by` link to. The device knows a
/// colleague's name only, and its own member's email and roles; what only
/// the server knows (the reporting line, when someone joined) is left out
/// rather than answered as empty. A standalone workspace's one member
/// reports to no one. An unknown or malformed id is the server's `404`.
async fn user(
    State(host): State<DeviceHost>,
    Path((_workspace, user_id)): Path<(String, String)>,
) -> Response {
    let Ok(user_id) = Uuid::parse_str(&user_id) else {
        return user_not_found();
    };
    let directory = match host.directory().await {
        Ok(directory) => directory,
        Err(response) => return response,
    };
    let Some(name) = directory.members.get(&user_id) else {
        return user_not_found();
    };
    let mut user = serde_json::Map::new();
    user.insert("id".into(), json!(user_id));
    user.insert("name".into(), json!(name));
    if user_id == host.0.caller.user_id {
        user.insert("email".into(), json!(host.0.member.email));
        user.insert("roles".into(), json!(host.0.member.roles));
        if host.0.mode == Mode::Standalone {
            user.insert("manager".into(), Value::Null);
        }
    }
    Json(Value::Object(user)).into_response()
}

fn user_not_found() -> Response {
    problem(
        StatusCode::NOT_FOUND,
        "resource.unavailable",
        "the requested resource is unavailable",
    )
}

/// `GET .../roles` from the offline directory.
async fn roles(State(host): State<DeviceHost>) -> Response {
    match host.directory().await {
        Ok(directory) => Json(json!({
            "data": directory
                .roles
                .iter()
                .map(|(id, name)| json!({"id": id, "name": name}))
                .collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(response) => response,
    }
}

/// The member's appearance on a synced device (ADR 0047 §8), answered as
/// the server's `/me/appearance` answers it: the replica's copy, or a choice
/// made here that the next sync sends. A local workspace serves no such
/// route: its one member's choice stays with the device.
fn appearance_answer(kept: Option<platform_objects::ReplicaAppearance>) -> Response {
    let body = match kept {
        Some(kept) => json!({"chosen": true, "theme": kept.choice.theme, "mode": kept.choice.mode}),
        None => json!({"chosen": false, "theme": null, "mode": "system"}),
    };
    let mut response = Json(body).into_response();
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn invalid_appearance() -> Response {
    problem(
        StatusCode::BAD_REQUEST,
        "appearance.invalid",
        "a theme id or null, and a mode of system, light or dark",
    )
}

/// `GET .../me/appearance`.
async fn appearance(State(host): State<DeviceHost>) -> Response {
    if let Err(response) = host.unlocked().await {
        return response;
    }
    match host.0.engine.replica_appearance().await {
        Ok(kept) => appearance_answer(kept),
        Err(_) => offline(),
    }
}

/// `PUT .../me/appearance`: kept on the device and sent with the next sync.
async fn choose_appearance(
    State(host): State<DeviceHost>,
    change: Result<
        Json<platform_objects::MemberAppearanceChoice>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    if let Err(response) = host.unlocked().await {
        return response;
    }
    let Ok(Json(change)) = change else {
        return invalid_appearance();
    };
    match host.0.engine.choose_appearance(change).await {
        Ok(kept) => appearance_answer(Some(kept)),
        Err(platform_objects::ObjectError::Validation(_)) => invalid_appearance(),
        Err(_) => offline(),
    }
}

async fn workspaces(State(host): State<DeviceHost>) -> Json<Value> {
    Json(json!({
        "data": [{
            "id": host.0.caller.tenant_id,
            "name": host.0.workspace.name,
            "roles": host.0.member.roles,
            "mode": host.0.mode.as_str(),
        }]
    }))
}

/// Navigation and permissions from the engine, as the server's
/// contribution endpoint gives them; plugin pages are server-delivered and
/// absent offline. A workspace that cannot be read now, as while the phone
/// is locked, is refused with the engine's own code, never shown as empty.
async fn ui(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
) -> Result<Json<Value>, Response> {
    let (mut navigation, mut permissions) =
        platform_objects_http::ui_contributions(&host, &caller).await?;
    match host.0.mode {
        Mode::Replica => {
            permissions.retain(|permission| !SERVER_ONLY_PERMISSIONS.contains(&permission.as_str()))
        }
        // Reports are not served in a local workspace yet, so neither
        // their permission nor their navigation entry is offered.
        Mode::Standalone => {
            permissions
                .retain(|permission| permission != platform_objects::REPORTS_MANAGE_PERMISSION);
            navigation.retain(|entry| entry["id"] != "reports");
            navigation.extend(device_navigation(&host, &caller, &navigation).await?);
        }
    }
    permissions.sort();
    permissions.dedup();
    // The apps the carried plugins declare (ADR 0041 §6), resolved by the
    // engine for the member as on the server. A local workspace serves no
    // reports, so their items and the reports page are left out there.
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    let apps = platform_objects_http::app_contributions(
        &host,
        &caller,
        &manifests,
        host.0.mode == Mode::Replica,
    )
    .await?;
    // Their guided creates (ADR 0046 §8), resolved for the member as on the
    // server.
    let guided_creates =
        platform_objects_http::guided_create_contributions(&host, &caller, &manifests).await?;
    // The themes it offers (ADR 0047 §8): the default and those of the
    // carried plugins without objects the workspace enabled. A replica's
    // plugins are the server's, which it does not tell the device yet.
    let enabled = match host.0.mode {
        Mode::Standalone => host
            .0
            .objectless_plugins
            .read()
            .map(|enabled| plugins::enabled_objectless(&enabled))
            .unwrap_or_default(),
        Mode::Replica => Vec::new(),
    };
    let themed: Vec<&plugin_contract::Manifest> = enabled.iter().collect();
    // The owner of a local workspace chooses its default (§8).
    let default_theme = platform_objects_http::workspace_default_theme(&host, &caller).await?;
    let themes = platform_objects_http::theme_contributions(
        &themed,
        default_theme.as_deref(),
        caller.language,
    );
    // Record drafts are kept in this host (ADR 0036 §10).
    let drafts = drafts::contribution(&host).await?;
    let revision = format!(
        "device.{:016x}",
        stable_hash(
            &json!([
                navigation,
                permissions,
                apps,
                guided_creates,
                platform_objects_http::themes_revision_part(&themes),
                drafts,
                caller
                    .language
                    .map(plugin_contract::languages::Language::as_str),
                host.0.mode.as_str()
            ])
            .to_string()
        )
    );
    let mut contributions = json!({
        "navigation": navigation,
        "permissions": permissions,
        "apps": apps,
        "guided_creates": guided_creates,
        "themes": themes,
        "revision": revision,
        "mode": host.0.mode.as_str(),
    });
    // Only a host that takes route messages says so; the server's
    // contributions never do, so the web shell sends none there.
    if host.0.routes.is_some() {
        contributions["route_context"] = Value::Bool(true);
    }
    contributions["drafts"] = drafts;
    // A replica holds the member's sync conflicts for review (ADR 0036
    // slice 2); the server's contributions never say so, and a local
    // workspace has no server to conflict with.
    if host.0.mode == Mode::Replica {
        contributions["sync_conflicts"] = Value::Bool(true);
    }
    Ok(Json(contributions))
}

/// `GET .../dashboard-cards/{card_id}`: one card of the carried plugins
/// (ADR 0041 §5), answered by the engine over the replica as on the
/// server. A local workspace serves no reports, so it answers no report
/// card.
async fn dashboard_card(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, card_id)): Path<(Uuid, String)>,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::dashboard_card(
        &host,
        &caller,
        &manifests,
        &card_id,
        host.0.mode == Mode::Replica,
        true,
    )
    .await
}

/// `GET .../objects/{object}/records/{record}/call`: who the record's Call
/// button dials (ADR 0041 §8), by what the carried plugins declare.
async fn record_call(
    State(host): State<DeviceHost>,
    Path((_workspace, object, record)): Path<(Uuid, String, String)>,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::record_call(&host, host.caller(), &manifests, &object, &record).await
}

/// `GET .../apps/{app_id}/layout`: the member's own arrangement of an app
/// of the carried plugins (ADR 0048 §5). Served in a local workspace; a
/// synced device leaves arrangements to the server until they sync (slice
/// 5), so the boundary refuses the route there.
async fn dashboard_layout(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id)): Path<(Uuid, String)>,
) -> Response {
    // The replica holds no copy of the server's, so it answers none
    // rather than "not arranged".
    if host.0.mode == Mode::Replica {
        return server_only();
    }
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::dashboard_layout(&host, &caller, &manifests, &app_id).await
}

/// `PUT .../apps/{app_id}/layout`.
async fn put_dashboard_layout(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id)): Path<(Uuid, String)>,
    Extension(request_id): Extension<RequestId>,
    body: Result<
        Json<platform_objects::PutDashboardLayout>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::put_dashboard_layout(
        &host,
        &caller,
        &request_id,
        &manifests,
        &app_id,
        body,
    )
    .await
}

/// `DELETE .../apps/{app_id}/layout`.
async fn reset_dashboard_layout(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id)): Path<(Uuid, String)>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::reset_dashboard_layout(&host, &caller, &request_id, &manifests, &app_id)
        .await
}

/// `GET .../apps/{app_id}/widgets`: the member's own widgets on an app of
/// the carried plugins (ADR 0048 §5). Served in a local workspace; a
/// synced device leaves them to the server until they sync (slice 5).
async fn personal_widgets(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id)): Path<(Uuid, String)>,
) -> Response {
    // The replica holds no copy of the server's, so it answers none
    // rather than "no widgets".
    if host.0.mode == Mode::Replica {
        return server_only();
    }
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::personal_widgets(&host, &caller, &manifests, &app_id).await
}

/// `POST .../apps/{app_id}/widgets`.
async fn create_personal_widget(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id)): Path<(Uuid, String)>,
    Extension(request_id): Extension<RequestId>,
    body: Result<
        Json<platform_objects::PutPersonalWidget>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::create_personal_widget(
        &host,
        &caller,
        &request_id,
        &manifests,
        &app_id,
        body,
    )
    .await
}

/// `PUT .../apps/{app_id}/widgets/{widget_id}`.
async fn update_personal_widget(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id, widget_id)): Path<(Uuid, String, Uuid)>,
    Extension(request_id): Extension<RequestId>,
    body: Result<
        Json<platform_objects::PutPersonalWidget>,
        axum::extract::rejection::JsonRejection,
    >,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::update_personal_widget(
        &host,
        &caller,
        &request_id,
        &manifests,
        &app_id,
        widget_id,
        body,
    )
    .await
}

/// `DELETE .../apps/{app_id}/widgets/{widget_id}`.
async fn delete_personal_widget(
    State(host): State<DeviceHost>,
    Extension(caller): Extension<Caller>,
    Path((_workspace, app_id, widget_id)): Path<(Uuid, String, Uuid)>,
    Extension(request_id): Extension<RequestId>,
) -> Response {
    let manifests = plugins::bundled_manifests();
    let manifests: Vec<&plugin_contract::Manifest> = manifests.iter().collect();
    platform_objects_http::delete_personal_widget(
        &host,
        &caller,
        &request_id,
        &manifests,
        &app_id,
        widget_id,
    )
    .await
}

/// Objects a plugin keeps out of navigation because, on a server, its own
/// pages serve them (Contacts, until ADR 0035 slice 6 moves those pages to
/// the engine's). A local workspace has no plugin pages, so the engine's
/// record pages serve them and the device lists them, after the objects
/// the engine lists. Their definitions are unchanged: the entry is only
/// offered when the owner can read the object, and the engine decides
/// every request as for any other object.
const DEVICE_NAVIGATION: [&str; 2] = ["platform.contacts:person", "platform.contacts:organisation"];

async fn device_navigation(
    host: &DeviceHost,
    caller: &Caller,
    listed: &[Value],
) -> Result<Vec<Value>, Response> {
    let objects = host
        .speaking(caller)
        .list_objects()
        .await
        .map_err(platform_objects_http::error_response)?;
    Ok(DEVICE_NAVIGATION
        .iter()
        .enumerate()
        .filter_map(|(position, api_name)| {
            let id = format!("objects.{api_name}");
            if listed.iter().any(|entry| entry["id"] == id.as_str()) {
                return None;
            }
            let (object, _) = objects
                .iter()
                .find(|(object, access)| object.api_name == *api_name && access.read)?;
            Some(json!({
                "id": id,
                "label": object.plural_label,
                "route": format!("/o/{api_name}"),
                "icon": "cube",
                "order": DEVICE_NAVIGATION_ORDER + i32::try_from(position).unwrap_or(0),
            }))
        })
        .collect())
}

/// After the objects the engine lists (from 1000) and before reports (5000).
const DEVICE_NAVIGATION_ORDER: i32 = 4000;

/// `POST .../ui/route`: the route the web shell now shows (ADR 0034 §9).
/// The message is untrusted: only its shape is accepted, its object must
/// be one the member reads in the replica, and its record id one of that
/// object's. It is passed on as data and never run or rendered.
async fn route_message(State(host): State<DeviceHost>, request: Request) -> Response {
    let Some(routes) = host.0.routes.clone() else {
        return problem(
            StatusCode::NOT_FOUND,
            "resource.unavailable",
            "the requested resource is unavailable",
        );
    };
    // Taken on arrival: a later message that needs no lookup must not be
    // overwritten by this one once its lookup finishes.
    let ticket = routes.ticket();
    let json = request
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
        });
    let refused = |error: route::RouteError| {
        let status = match error {
            route::RouteError::ObjectNotFound => StatusCode::NOT_FOUND,
            _ => StatusCode::BAD_REQUEST,
        };
        problem(status, error.code(), &error.to_string())
    };
    if !json {
        return refused(route::RouteError::Invalid(
            "the route message is application/json",
        ));
    }
    let Ok(body) = axum::body::to_bytes(request.into_body(), route::MESSAGE_LIMIT).await else {
        return refused(route::RouteError::Invalid("the route message is too large"));
    };
    let message = match route::RouteMessage::parse(&body) {
        Ok(message) => message,
        Err(error) => return refused(error),
    };
    if let Some(object) = &message.object {
        match host.0.engine.describe(object).await {
            Ok((definition, _)) => {
                if !message.record_matches(&definition.key_prefix) {
                    return refused(route::RouteError::RecordIdInvalid);
                }
            }
            Err(platform_objects::ObjectError::NotFound) => {
                return refused(route::RouteError::ObjectNotFound)
            }
            Err(platform_objects::ObjectError::Conflict(code)) => {
                return problem(
                    StatusCode::CONFLICT,
                    code,
                    "the device must reach the server before this workspace opens again",
                )
            }
            Err(_) => return offline(),
        }
    }
    // A message that was overtaken is answered as taken: the shell already
    // sent the page it shows now.
    routes.set(
        ticket,
        route::CurrentRoute {
            workspace: host.0.caller.tenant_id,
            route: message.route,
            object: message.object,
            record_id: message.record_id,
        },
    );
    StatusCode::NO_CONTENT.into_response()
}

/// FNV-1a, as the server's revision uses.
fn stable_hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The bridge: the routes over a [`DeviceHost`], answered in process.
#[derive(Clone)]
pub struct Bridge {
    router: Router,
    host: DeviceHost,
}

impl Bridge {
    pub fn new(host: DeviceHost) -> Self {
        let router = Router::new()
            .route("/api/v1/me", get(me))
            .route("/api/v1/workspaces", get(workspaces))
            .route("/api/v1/workspaces/:workspace_id/ui/contributions", get(ui))
            .route(
                "/api/v1/workspaces/:workspace_id/dashboard-cards/:card_id",
                get(dashboard_card),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/call",
                get(record_call),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/apps/:app_id/layout",
                get(dashboard_layout)
                    .put(put_dashboard_layout)
                    .delete(reset_dashboard_layout),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/apps/:app_id/widgets",
                get(personal_widgets).post(create_personal_widget),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/apps/:app_id/widgets/:widget_id",
                axum::routing::put(update_personal_widget).delete(delete_personal_widget),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/ui/route",
                post(route_message),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/drafts",
                get(drafts::list).delete(drafts::clear),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/drafts/sweep",
                post(drafts::sweep),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/drafts/notices",
                get(drafts::notices).post(drafts::acknowledge_notices),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/drafts/:draft_id",
                get(drafts::get_one)
                    .put(drafts::put)
                    .delete(drafts::delete)
                    .layer(axum::extract::DefaultBodyLimit::max(drafts::PUT_BODY_MAX)),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/recycle-bin",
                get(recycle_bin::status),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/recycle-bin/told",
                post(recycle_bin::told),
            )
            .route("/api/v1/workspaces/:workspace_id/users", get(users))
            .route("/api/v1/workspaces/:workspace_id/users/:user_id", get(user))
            .route("/api/v1/workspaces/:workspace_id/roles", get(roles))
            .route(
                "/api/v1/workspaces/:workspace_id/me/appearance",
                get(appearance).put(choose_appearance),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/sync/conflicts",
                get(conflicts::list),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/sync/conflicts/:object/:record_id/settle",
                post(conflicts::settle),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/sync/conflicts/:object/:record_id",
                axum::routing::delete(conflicts::dismiss),
            )
            .merge(platform_objects_http::routes::<DeviceHost>())
            .layer(middleware::from_fn_with_state(host.clone(), boundary))
            .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
            .with_state(host.clone());
        Self { router, host }
    }

    /// The open workspace's id, for the shell's own requests through the
    /// bridge as its member (Add to Contacts reads a record and records a
    /// save, ADR 0052 §3).
    pub fn workspace_id(&self) -> Uuid {
        self.host.caller().tenant_id
    }

    /// The host the bridge answers over.
    pub(crate) fn host(&self) -> &DeviceHost {
        &self.host
    }

    /// Answers one request as the server would. After a write, the
    /// member's changes it committed are reported to the change feed
    /// before the answer returns.
    pub async fn handle(&self, request: http::Request<Vec<u8>>) -> http::Response<Vec<u8>> {
        let writes = !matches!(
            *request.method(),
            Method::GET | Method::HEAD | Method::OPTIONS
        ) && !request.uri().path().ends_with("/ui/route");
        use std::sync::atomic::Ordering::SeqCst;
        let removes = *request.method() == Method::POST
            && ["/recycle-bin/delete", "/recycle-bin/empty"]
                .iter()
                .any(|route| request.uri().path().ends_with(route));
        let response = match self.host.0.closing.as_ref().filter(|_| removes) {
            Some(closing) => {
                // Heard from before the first step, so none is missed.
                let mut waiting = closing.waiting.subscribe();
                // Before too, for a backup made as the workspace closes.
                closing.changed.store(true, SeqCst);
                // Dropped at any moment, what is not committed is undone.
                tokio::select! {
                    biased;
                    () = given_up(&mut waiting) => {
                        // What had gone by then is a change all the same.
                        closing.changed.store(true, SeqCst);
                        collected(workspace_locked()).await
                    }
                    response = self.answer(request) => response,
                }
            }
            None => self.answer(request).await,
        };
        if writes {
            if let Some(tap) = &self.host.0.feed {
                if let Err(error) = tap.local_writes(&self.host.0.engine).await {
                    // Read again after the next write or sync step.
                    tracing::warn!(%error, "the change log could not be read for the feed");
                }
            }
        }
        response
    }

    async fn answer(&self, request: http::Request<Vec<u8>>) -> http::Response<Vec<u8>> {
        let request = request.map(Body::from);
        let response = match self.router.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        collected(response).await
    }
}

/// The response with its body read, as the shell takes it.
async fn collected(response: Response) -> http::Response<Vec<u8>> {
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, BODY_LIMIT).await {
        Ok(bytes) => http::Response::from_parts(parts, bytes.to_vec()),
        Err(_) => {
            let (parts, body) = offline().into_parts();
            let bytes = axum::body::to_bytes(body, BODY_LIMIT)
                .await
                .map(|bytes| bytes.to_vec())
                .unwrap_or_default();
            http::Response::from_parts(parts, bytes)
        }
    }
}

/// What the app shares with an open local workspace's host.
#[derive(Clone)]
pub(crate) struct Closing {
    /// How many wait to lock, close or delete the workspace.
    pub waiting: tokio::sync::watch::Sender<usize>,
    /// Whether the workspace changed since its last automatic backup.
    pub changed: Arc<std::sync::atomic::AtomicBool>,
}

/// Ends once something waits to lock, close or delete the workspace.
async fn given_up(waiting: &mut tokio::sync::watch::Receiver<usize>) {
    if *waiting.borrow_and_update() == 0 && waiting.changed().await.is_err() {
        // The app itself is going; nothing waits any more.
        std::future::pending::<()>().await;
    }
}

fn workspace_locked() -> Response {
    problem(
        StatusCode::CONFLICT,
        "storage.workspace_locked",
        "the workspace is being locked or closed; ask again once it is open",
    )
}
