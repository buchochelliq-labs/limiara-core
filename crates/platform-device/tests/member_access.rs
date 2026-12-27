//! A member's access that changes with no definition moving (ADR 0024,
//! "Access that changes without a definition"), through the device's own
//! controller: its sync loop, its profile refresh and its bridge, against
//! the server's real object routes over HTTP. A role that gains or loses a
//! permission, and a member put in or taken out of a role, reach the
//! replica's file, the bridge and the loop's pushes in the same session.

use async_trait::async_trait;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use platform_device::app::{
    AppSettings, Browser, Controller, DeviceProfile, MemoryVault, PendingRedirect, Phase,
    ProfileMember, ProfileWorkspace, Redirects, Services, SessionVault, StoredSession,
};
use platform_device::{device_databases, MemoryKeys};
use platform_objects::store::sqlite::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::{
    MutationContext, ObjectCaller, ObjectService, ObjectStore, OBJECTS_MANAGE_PERMISSION,
    RECORDS_MODIFY_ALL_PERMISSION,
};
use platform_objects_http::{Caller, ObjectsHost};
use platform_storage::sqlite::SqliteTenantDatabases;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;
use tower_http::request_id::{MakeRequestUuid, SetRequestIdLayer};
use uuid::Uuid;

const GRADE_READ: &str = "accounts.grade.read";
const GRADE_WRITE: &str = "accounts.grade.write";

/// What the server holds of one member: the permissions their roles give
/// them and the roles they are in.
#[derive(Clone, Default)]
struct Access {
    permissions: BTreeSet<String>,
    roles: Vec<Uuid>,
}

type Members = Arc<Mutex<BTreeMap<Uuid, Access>>>;

#[derive(Clone)]
struct Server {
    store: Arc<dyn ObjectStore>,
    members: Members,
    workspace: Uuid,
    role: Uuid,
    device: Uuid,
    /// Who signs in in the browser next.
    signs_in: Arc<Mutex<Uuid>>,
    /// How many times a device read the object list: once each time it
    /// takes the definitions.
    definitions_read: Arc<AtomicUsize>,
    /// How many times a device read its profile.
    profiles_read: Arc<AtomicUsize>,
    /// How many composite requests arrived: each is one push.
    pushes: Arc<AtomicUsize>,
}

impl Server {
    fn access(&self, user: Uuid) -> Access {
        self.members
            .lock()
            .expect("members")
            .get(&user)
            .cloned()
            .unwrap_or_default()
    }
}

#[async_trait]
impl ObjectsHost for Server {
    /// Like the workspace API: the request's permissions, and the member's
    /// roles as they are when the engine is built.
    async fn engine(&self, caller: &Caller) -> Result<ObjectService, Response> {
        Ok(ObjectService::new(
            self.store.clone(),
            ObjectCaller::new(
                caller.tenant_id,
                caller.user_id,
                caller.permissions.clone(),
                self.access(caller.user_id).roles,
            ),
        ))
    }

    async fn name_users(&self, _tenant_id: Uuid, _value: &mut Value) {}

    async fn workspace_roles(&self, _tenant_id: Uuid) -> Result<BTreeMap<Uuid, String>, Response> {
        Ok(BTreeMap::from([(self.role, "Sales".to_owned())]))
    }

    async fn member_names(&self, _tenant_id: Uuid, _users: &[Uuid]) -> BTreeMap<Uuid, String> {
        BTreeMap::new()
    }

    async fn is_member(&self, _tenant_id: Uuid, _user_id: Uuid) -> Result<bool, Response> {
        Ok(true)
    }
}

/// The access token is the member's id; their permissions are the server's
/// when the request arrives, as a principal's are.
async fn authenticate(State(server): State<Server>, mut request: Request, next: Next) -> Response {
    let user = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(|value| Uuid::parse_str(value).ok());
    let Some(user_id) = user else {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    };
    if request.method() == axum::http::Method::GET && request.uri().path().ends_with("/objects") {
        server.definitions_read.fetch_add(1, Ordering::SeqCst);
    }
    if request.uri().path().ends_with("/composite") {
        server.pushes.fetch_add(1, Ordering::SeqCst);
    }
    request.extensions_mut().insert(Caller {
        tenant_id: server.workspace,
        user_id,
        permissions: server.access(user_id).permissions,
        source: platform_objects::MutationSource::device(Some(server.device)),
        language: None,
    });
    next.run(request).await
}

/// The system browser, where whoever the server says signs in at once and
/// is sent back to the app.
#[derive(Default)]
struct SignsIn(Mutex<Option<tokio::sync::oneshot::Sender<url::Url>>>);

impl Browser for SignsIn {
    fn open(&self, url: &str) -> Result<(), String> {
        let login = url::Url::parse(url).map_err(|error| error.to_string())?;
        let query: BTreeMap<_, _> = login.query_pairs().into_owned().collect();
        let mut back =
            url::Url::parse(&query["redirect_uri"]).map_err(|error| error.to_string())?;
        back.query_pairs_mut()
            .append_pair("code", "once")
            .append_pair("state", &query["state"]);
        let waiting = self.0.lock().expect("waiting").take();
        waiting
            .ok_or("nobody waits for the redirect")?
            .send(back)
            .map_err(|_| "the app stopped waiting".to_owned())
    }
}

#[async_trait]
impl Redirects for SignsIn {
    async fn prepare(&self) -> Result<PendingRedirect, String> {
        let (sender, redirect) = tokio::sync::oneshot::channel();
        *self.0.lock().expect("waiting") = Some(sender);
        Ok(Box::pin(async move {
            redirect.await.map_err(|error| error.to_string())
        }))
    }
}

/// A vault whose saves wait while `stalled` is set, like a keychain that
/// takes its time.
#[derive(Default)]
struct SlowVault {
    held: MemoryVault,
    stalled: AtomicBool,
}

#[async_trait]
impl SessionVault for SlowVault {
    async fn load(&self) -> Result<Option<StoredSession>, platform_device::app::VaultError> {
        self.held.load().await
    }

    async fn save(&self, session: &StoredSession) -> Result<(), platform_device::app::VaultError> {
        while self.stalled.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.held.save(session).await
    }

    async fn delete(&self) -> Result<(), platform_device::app::VaultError> {
        self.held.delete().await
    }
}

struct World {
    _server_directory: tempfile::TempDir,
    device_directory: tempfile::TempDir,
    server_files: Arc<SqliteTenantDatabases>,
    server: Server,
    app: axum::Router,
    address: std::net::SocketAddr,
    workspace: Uuid,
    role: Uuid,
    admin: Uuid,
    member: Uuid,
    keys: Arc<MemoryKeys>,
}

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

impl World {
    /// A server with an account object the role may read and change, a
    /// `grade` field, and a member in the role holding `permissions`.
    async fn new(permissions: &[&str]) -> Self {
        let server_directory = tempfile::tempdir().expect("server dir");
        let server_files = Arc::new(SqliteTenantDatabases::new(
            server_directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(server_files.clone()));
        let workspace = Uuid::now_v7();
        let role = Uuid::now_v7();
        let (admin, member) = (Uuid::now_v7(), Uuid::now_v7());
        let members: Members = Arc::new(Mutex::new(BTreeMap::from([
            (
                admin,
                Access {
                    permissions: set(&[
                        OBJECTS_MANAGE_PERMISSION,
                        RECORDS_MODIFY_ALL_PERMISSION,
                        GRADE_READ,
                        GRADE_WRITE,
                    ]),
                    roles: Vec::new(),
                },
            ),
            (
                member,
                Access {
                    permissions: set(permissions),
                    roles: vec![role],
                },
            ),
        ])));
        let server = Server {
            store,
            members,
            workspace,
            role,
            device: Uuid::now_v7(),
            signs_in: Arc::new(Mutex::new(member)),
            definitions_read: Arc::new(AtomicUsize::new(0)),
            profiles_read: Arc::new(AtomicUsize::new(0)),
            pushes: Arc::new(AtomicUsize::new(0)),
        };
        let users = json!({"data": [
            {"id": member, "name": "Ada Lovelace", "manager_id": null},
        ], "can_manage": false});
        let roles = json!({"data": [{"id": role, "name": "Sales"}]});
        let profiles = server.clone();
        let signs_in = server.signs_in.clone();
        let app = platform_objects_http::routes::<Server>()
            .route(
                "/api/v1/workspaces/:workspace_id/users",
                axum::routing::get(move || async move { axum::Json(users) }),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/roles",
                axum::routing::get(move || async move { axum::Json(roles) }),
            )
            // `GET /devices/current`: the member as the server holds them
            // now, with the same permissions and role ids its engine uses.
            .route(
                "/api/v1/workspaces/:workspace_id/devices/current",
                axum::routing::get(move |axum::Extension(caller): axum::Extension<Caller>| {
                    let server = profiles.clone();
                    let member = caller.user_id;
                    async move {
                        server.profiles_read.fetch_add(1, Ordering::SeqCst);
                        let access = server.access(member);
                        axum::Json(json!({
                            "device": {"id": server.device},
                            "member": {
                                "id": member,
                                "display_name": "Ada Lovelace",
                                "email": null,
                                "permissions": access.permissions,
                                "roles": if access.roles.is_empty() { json!([]) } else { json!(["Sales"]) },
                                "role_ids": access.roles,
                            },
                            "workspace": {"id": server.workspace, "name": "Analytical Engines"},
                        }))
                    }
                }),
            )
            .layer(middleware::from_fn_with_state(server.clone(), authenticate))
            .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
            .with_state(server.clone())
            .route(
                "/oauth/token",
                axum::routing::post(move || async move {
                    let member = *signs_in.lock().expect("signs in");
                    axum::Json(json!({
                        "access_token": member.to_string(),
                        "refresh_token": "refresh-1",
                        "token_type": "Bearer",
                        "expires_in": 900,
                        "workspace_id": workspace,
                        "device_id": Uuid::now_v7(),
                        "offline_limit_seconds": 3_600,
                    }))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let address = listener.local_addr().expect("address");
        let served = app.clone();
        tokio::spawn(async move { axum::serve(listener, served).await });
        let world = Self {
            _server_directory: server_directory,
            device_directory: tempfile::tempdir().expect("device dir"),
            server_files,
            server,
            app,
            address,
            workspace,
            role,
            admin,
            member,
            keys: Arc::new(MemoryKeys::new()),
        };
        world.define().await;
        world
    }

    /// One request to the server as `user`.
    async fn call(
        &self,
        user: Uuid,
        method: &str,
        rest: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("/api/v1/workspaces/{}{rest}", self.workspace))
            .header("authorization", format!("Bearer {user}"));
        let bytes = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                serde_json::to_vec(&body).expect("body")
            }
            None => Vec::new(),
        };
        let response = self
            .app
            .clone()
            .oneshot(
                request
                    .body(axum::body::Body::from(bytes))
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("body");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("JSON response")
        };
        (status, value)
    }

    async fn define(&self) {
        let (status, body) = self
            .call(
                self.admin,
                "POST",
                "/objects",
                Some(json!({"name": "account", "label": "Account", "plural_label": "Accounts"})),
            )
            .await;
        assert_eq!(status, 201, "{body}");
        for field in ["grade", "notes"] {
            let (status, body) = self
                .call(
                    self.admin,
                    "POST",
                    "/objects/custom:account/fields",
                    Some(json!({"name": field, "label": field, "field_type": "text"})),
                )
                .await;
            assert_eq!(status, 201, "{body}");
        }
        let (status, body) = self
            .call(
                self.admin,
                "PUT",
                &format!("/objects/custom:account/permissions/{}", self.role),
                Some(
                    json!({"read": true, "create": true, "edit": true, "delete": true,
                            "view_all": true, "modify_all": true}),
                ),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }

    /// A setting of the `grade` field changes, as an administrator's does.
    async fn grade_needs(&self, change: Value) {
        let (_, described) = self
            .call(self.admin, "GET", "/objects/custom:account", None)
            .await;
        let version = described["fields"]
            .as_array()
            .expect("fields")
            .iter()
            .find(|field| field["api_name"] == json!("custom:grade"))
            .expect("grade")["version"]
            .clone();
        let mut change = change;
        change["expected_version"] = version;
        let (status, body) = self
            .call(
                self.admin,
                "PATCH",
                "/objects/custom:account/fields/custom:grade",
                Some(change),
            )
            .await;
        assert_eq!(status, 200, "{body}");
    }

    /// An account on the server; its id.
    async fn account(&self, values: Value) -> String {
        let (status, record) = self
            .call(
                self.admin,
                "POST",
                "/objects/custom:account/records",
                Some(values),
            )
            .await;
        assert_eq!(status, 201, "{record}");
        record["id"].as_str().expect("id").to_owned()
    }

    /// The member's roles' permissions, and the roles they are in, change
    /// on the server: no definition and no record moves.
    fn member_becomes(&self, permissions: &[&str], roles: &[Uuid]) {
        self.server.members.lock().expect("members").insert(
            self.member,
            Access {
                permissions: set(permissions),
                roles: roles.to_vec(),
            },
        );
    }

    /// The device's controller for the member as the device last knew
    /// them, opened and syncing.
    async fn device(&self, permissions: &[&str]) -> Arc<Controller> {
        self.device_keeping(permissions, Arc::new(MemoryVault::default()))
            .await
    }

    /// The same, keeping its session in `vault`.
    async fn device_keeping(
        &self,
        permissions: &[&str],
        vault: Arc<dyn SessionVault>,
    ) -> Arc<Controller> {
        let browser = Arc::new(SignsIn::default());
        vault
            .save(&StoredSession {
                server: format!("http://{}", self.address),
                refresh_token: "refresh".into(),
                offline_limit_seconds: 3_600,
                profile: DeviceProfile {
                    device_id: self.server.device,
                    member: ProfileMember {
                        id: self.member,
                        display_name: "Ada Lovelace".into(),
                        email: None,
                        permissions: set(permissions),
                        roles: set(&["Sales"]),
                        role_ids: vec![self.role],
                    },
                    workspace: ProfileWorkspace {
                        id: self.workspace,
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
        let controller = Controller::new(
            self.device_directory.path(),
            AppSettings {
                redirect_uri: "http://127.0.0.1:47185/callback".into(),
                device_name: "Test".into(),
                platform: "desktop".into(),
            },
            Services {
                vault,
                keys: self.keys.clone(),
                local_workspaces: Arc::new(platform_device::app::MemoryLocalWorkspaces::default()),
                local_keys: Arc::new(platform_device::app::MemoryLocalKeys::default()),
                backup_keys: Arc::new(platform_device::backup::MemoryBackupKeys::default()),
                backup_folders: Arc::new(platform_device::auto_backup::NoBackupFolders),
                browser: browser.clone(),
                redirects: browser.clone(),
            },
        );
        controller.resume().await;
        controller
    }

    /// One request to the device's bridge, as the shell makes it.
    async fn on_device(
        &self,
        controller: &Controller,
        method: &str,
        rest: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let bridge = controller.bridge().expect("the replica is open");
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("/api/v1/workspaces/{}{rest}", self.workspace));
        let bytes = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                serde_json::to_vec(&body).expect("body")
            }
            None => Vec::new(),
        };
        let response = bridge.handle(request.body(bytes).expect("request")).await;
        let status = response.status().as_u16();
        let value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).expect("JSON response")
        };
        (status, value)
    }

    async fn device_record(&self, controller: &Controller, id: &str) -> (u16, Value) {
        self.on_device(
            controller,
            "GET",
            &format!("/objects/custom:account/records/{id}"),
            None,
        )
        .await
    }

    /// Every cell of the replica's own file that holds `needle`, as
    /// `table.column`, read from the encrypted file beside the controller.
    async fn replica_cells_holding(&self, needle: &str) -> Vec<String> {
        let files = device_databases(self.device_directory.path(), self.keys.clone());
        let pool = files.pool(self.workspace).await.expect("replica file");
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&pool)
        .await
        .expect("tables");
        let mut found = Vec::new();
        for table in tables {
            let columns: Vec<String> =
                sqlx::query_scalar(&format!("SELECT name FROM pragma_table_info('{table}')"))
                    .fetch_all(&pool)
                    .await
                    .expect("columns");
            for column in columns {
                let hits: i64 = sqlx::query_scalar(&format!(
                    "SELECT count(*) FROM \"{table}\" WHERE instr(lower(CAST(\"{column}\" AS TEXT)), lower(?1)) > 0"
                ))
                .bind(needle)
                .fetch_one(&pool)
                .await
                .expect("scan");
                if hits > 0 {
                    found.push(format!("{table}.{column}"));
                }
            }
        }
        files.close_all().await;
        found
    }

    fn definitions_read(&self) -> usize {
        self.server.definitions_read.load(Ordering::SeqCst)
    }

    async fn finish(&self, controller: &Controller) {
        controller.shut_down().await;
        self.server_files.close_all().await;
    }
}

async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Waits until the device shows the record with `grade` as given.
async fn device_shows_grade(world: &World, controller: &Controller, id: &str, grade: Option<&str>) {
    eventually(&format!("the device shows grade {grade:?}"), || async {
        let (status, record) = world.device_record(controller, id).await;
        status == 200 && record.get("custom:grade").and_then(Value::as_str) == grade
    })
    .await;
}

/// A sync now, as when the OS wakes the app or the member pulls to refresh.
async fn sync_now(controller: &Controller) {
    let outcome = controller.wake(Duration::from_secs(30)).await;
    assert!(outcome.is_ok(), "{outcome:?}");
}

/// A role of the member's loses a field's read permission. The device's
/// next sync hears that the member's access changed, rereads their profile,
/// takes the definitions and removes every value of the field from the
/// replica's file. The member's unsent edit to the field goes with it and
/// is counted for the notice. With no further change, nothing more is
/// fetched.
#[tokio::test]
async fn a_field_lost_through_a_role_leaves_the_device_at_the_next_sync() {
    let world = World::new(&[GRADE_READ]).await;
    world
        .grade_needs(json!({"read_permission": GRADE_READ}))
        .await;
    let id = world
        .account(json!({"name": "Acme", "custom:grade": "Sapphire", "custom:notes": "Back door"}))
        .await;
    let controller = world.device(&[GRADE_READ]).await;
    device_shows_grade(&world, &controller, &id, Some("Sapphire")).await;
    assert!(!world.replica_cells_holding("Sapphire").await.is_empty());

    // The role loses the permission. The device has not heard: the member
    // changes the field, and the server refuses the change.
    world.member_becomes(&[], &[world.role]);
    let (status, body) = world
        .on_device(
            &controller,
            "PATCH",
            &format!("/objects/custom:account/records/{id}"),
            Some(json!({"expected_version": 1, "custom:grade": "Emerald"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(!world.replica_cells_holding("Emerald").await.is_empty());
    // The shell tells the loop of the change, which pushes it a moment
    // later, and the server refuses it: the sync below starts from there,
    // whichever of the two would have come first.
    let pushes = world.server.pushes.load(Ordering::SeqCst);
    controller.local_change();
    eventually("the change is pushed", || async {
        world.server.pushes.load(Ordering::SeqCst) > pushes
    })
    .await;
    let before = world.definitions_read();

    sync_now(&controller).await;
    for gem in ["Sapphire", "Emerald"] {
        let cells = world.replica_cells_holding(gem).await;
        assert!(cells.is_empty(), "{gem} is still held in {cells:?}");
    }
    assert_eq!(world.definitions_read(), before + 1);
    // The bridge shows nothing of the field, and the rest stayed.
    let (status, record) = world.device_record(&controller, &id).await;
    assert_eq!(status, 200, "{record}");
    assert_eq!(record.get("custom:grade"), None, "{record}");
    assert_eq!(record["custom:notes"], json!("Back door"));
    let (status, notices) = world
        .on_device(&controller, "GET", "/drafts/notices", None)
        .await;
    assert_eq!(status, 200, "{notices}");
    assert_eq!(notices["dropped"], json!(1), "{notices}");
    // The server kept its value.
    let (_, server) = world
        .call(
            world.admin,
            "GET",
            &format!("/objects/custom:account/records/{id}"),
            None,
        )
        .await;
    assert_eq!(server["custom:grade"], json!("Sapphire"));

    // Nothing changed since: another sync takes no definitions.
    let profiles = world.server.profiles_read.load(Ordering::SeqCst);
    sync_now(&controller).await;
    sync_now(&controller).await;
    assert_eq!(world.definitions_read(), before + 1);
    assert_eq!(world.server.profiles_read.load(Ordering::SeqCst), profiles);
    world.finish(&controller).await;
}

/// A role gains a field's read permission, and the app comes back to the
/// foreground: its profile refresh hands the sync loop the member's engine,
/// and the loop syncs at once, taking the field and its values, though no
/// definition and no record moved.
#[tokio::test]
async fn a_field_gained_through_a_role_arrives_when_the_profile_is_reread() {
    let world = World::new(&[]).await;
    world
        .grade_needs(json!({"read_permission": GRADE_READ}))
        .await;
    let id = world
        .account(json!({"name": "Acme", "custom:grade": "Sapphire"}))
        .await;
    let controller = world.device(&[]).await;
    device_shows_grade(&world, &controller, &id, None).await;
    assert!(world.replica_cells_holding("Sapphire").await.is_empty());

    world.member_becomes(&[GRADE_READ], &[world.role]);
    controller.refresh_profile().await.expect("profile");
    device_shows_grade(&world, &controller, &id, Some("Sapphire")).await;
    world.finish(&controller).await;
}

/// A reread whose caller is dropped part-way, as a wake's deadline drops
/// the sync loop's request, still leaves the loop and the bridge acting as
/// the member the server described: the field arrives. The profile it did
/// not finish storing is stored by the next reread.
#[tokio::test]
async fn a_profile_reread_that_is_dropped_part_way_is_still_applied() {
    let world = World::new(&[]).await;
    world
        .grade_needs(json!({"read_permission": GRADE_READ}))
        .await;
    let id = world
        .account(json!({"name": "Acme", "custom:grade": "Sapphire"}))
        .await;
    let vault = Arc::new(SlowVault::default());
    let controller = world.device_keeping(&[], vault.clone()).await;
    device_shows_grade(&world, &controller, &id, None).await;

    world.member_becomes(&[GRADE_READ], &[world.role]);
    vault.stalled.store(true, Ordering::SeqCst);
    let profiles = world.server.profiles_read.load(Ordering::SeqCst);
    let dropped =
        tokio::time::timeout(Duration::from_millis(500), controller.refresh_profile()).await;
    assert!(dropped.is_err(), "the reread finished: {dropped:?}");
    assert_eq!(
        world.server.profiles_read.load(Ordering::SeqCst),
        profiles + 1,
        "the profile was read before the reread was dropped"
    );
    vault.stalled.store(false, Ordering::SeqCst);

    controller.refresh_profile().await.expect("profile");
    let kept = vault.load().await.expect("vault").expect("session");
    assert!(
        kept.profile.member.permissions.contains(GRADE_READ),
        "the vault still holds the member as they were"
    );
    // The loop took the field and its values, and the bridge shows them:
    // both act as the member the server described.
    device_shows_grade(&world, &controller, &id, Some("Sapphire")).await;
    world.finish(&controller).await;
}

/// A member taken out of a role loses the object it alone let them read.
/// The open stream announces it, since the server looks the member's roles
/// up as it polls: the object and every record of it leave the replica's
/// file. Put back in the role, the member gets them again.
#[tokio::test]
async fn leaving_a_role_takes_its_object_off_the_device_and_joining_brings_it_back() {
    let world = World::new(&[]).await;
    let id = world
        .account(
            json!({"name": "Acme Holdings", "custom:grade": "Sapphire", "custom:notes": "Back door"}),
        )
        .await;
    let controller = world.device(&[]).await;
    device_shows_grade(&world, &controller, &id, Some("Sapphire")).await;

    world.member_becomes(&[], &[]);
    eventually("the object's records leave the device", || async {
        world
            .replica_cells_holding("Acme Holdings")
            .await
            .is_empty()
    })
    .await;
    for gone in ["Acme Holdings", "Sapphire", "Back door", id.as_str()] {
        let cells = world.replica_cells_holding(gone).await;
        assert!(cells.is_empty(), "{gone} is still held in {cells:?}");
    }
    let (status, _) = world.device_record(&controller, &id).await;
    assert_eq!(status, 404);
    let (status, objects) = world.on_device(&controller, "GET", "/objects", None).await;
    assert_eq!(status, 200);
    assert_eq!(objects["data"], json!([]), "{objects}");

    world.member_becomes(&[], &[world.role]);
    device_shows_grade(&world, &controller, &id, Some("Sapphire")).await;
    world.finish(&controller).await;
}

/// A member taken out of a role had an edit they had not sent to one of
/// its object's records. The replica keeps what they typed as a draft, as
/// for any record that leaves, but the bridge neither lists nor opens it
/// while the object is lost to them (ADR 0024 §4): it comes back with the
/// object.
#[tokio::test]
async fn a_lost_objects_kept_draft_is_not_read_through_the_bridge() {
    let world = World::new(&[]).await;
    let id = world.account(json!({"name": "Acme Holdings"})).await;
    let controller = world.device(&[]).await;
    eventually("the record arrives", || async {
        world.device_record(&controller, &id).await.0 == 200
    })
    .await;
    let (status, body) = world
        .on_device(
            &controller,
            "PATCH",
            &format!("/objects/custom:account/records/{id}"),
            Some(json!({"expected_version": 1, "custom:notes": "Typed offline"})),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    world.member_becomes(&[], &[]);
    eventually("the object's records leave the device", || async {
        world
            .replica_cells_holding("Acme Holdings")
            .await
            .is_empty()
    })
    .await;
    let (status, notices) = world
        .on_device(&controller, "GET", "/drafts/notices", None)
        .await;
    assert_eq!(status, 200, "{notices}");
    assert_eq!(notices["kept"], json!(1), "{notices}");
    let (status, drafts) = world.on_device(&controller, "GET", "/drafts", None).await;
    assert_eq!(status, 200, "{drafts}");
    assert_eq!(drafts["data"], json!([]), "{drafts}");
    let files = device_databases(world.device_directory.path(), world.keys.clone());
    let pool = files.pool(world.workspace).await.expect("replica file");
    let kept: Vec<String> = sqlx::query_scalar("SELECT draft_id FROM replica_drafts")
        .fetch_all(&pool)
        .await
        .expect("draft ids");
    files.close_all().await;
    assert_eq!(kept.len(), 1);
    let (status, draft) = world
        .on_device(&controller, "GET", &format!("/drafts/{}", kept[0]), None)
        .await;
    assert_eq!(status, 404, "{draft}");
    assert!(!draft.to_string().contains("Typed offline"), "{draft}");

    world.member_becomes(&[], &[world.role]);
    eventually("the draft is the member's again", || async {
        let (_, drafts) = world.on_device(&controller, "GET", "/drafts", None).await;
        drafts.to_string().contains("Typed offline")
    })
    .await;
    world.finish(&controller).await;
}

/// A role gains a field's write permission. Once the app has reread the
/// member's profile, the bridge lets them change the field, and the sync
/// loop, which acts as the same member, sends the change in the same
/// session: a loop that kept the engine it opened with would leave the
/// field out of every push.
#[tokio::test]
async fn a_write_permission_gained_through_a_role_is_pushed_in_the_same_session() {
    let world = World::new(&[]).await;
    world
        .grade_needs(json!({"write_permission": GRADE_WRITE}))
        .await;
    let id = world
        .account(json!({"name": "Acme", "custom:grade": "silver"}))
        .await;
    let controller = world.device(&[]).await;
    device_shows_grade(&world, &controller, &id, Some("silver")).await;
    let change = json!({"expected_version": 1, "custom:grade": "gold"});
    let (status, body) = world
        .on_device(
            &controller,
            "PATCH",
            &format!("/objects/custom:account/records/{id}"),
            Some(change.clone()),
        )
        .await;
    assert_eq!(status, 403, "{body}");

    world.member_becomes(&[GRADE_WRITE], &[world.role]);
    controller.refresh_profile().await.expect("profile");
    let (status, body) = world
        .on_device(
            &controller,
            "PATCH",
            &format!("/objects/custom:account/records/{id}"),
            Some(change),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    controller.local_change();
    eventually("the change reaches the server", || async {
        let (_, server) = world
            .call(
                world.admin,
                "GET",
                &format!("/objects/custom:account/records/{id}"),
                None,
            )
            .await;
        server["custom:grade"] == json!("gold")
    })
    .await;
    world.finish(&controller).await;
}

/// What the bridge shows of the edits handed back to the member: the
/// draft's kept values, as the Drafts page reads them.
async fn returned_values(world: &World, controller: &Controller) -> Vec<Value> {
    let (status, drafts) = world.on_device(controller, "GET", "/drafts", None).await;
    assert_eq!(status, 200, "{drafts}");
    drafts["data"]
        .as_array()
        .expect("drafts")
        .iter()
        .filter(|draft| draft["document"]["kept"]["reason"] == json!("not_writable"))
        .map(|draft| draft["document"]["kept"]["values"].clone())
        .collect()
}

async fn server_grade(world: &World, id: &str) -> Value {
    let (_, server) = world
        .call(
            world.admin,
            "GET",
            &format!("/objects/custom:account/records/{id}"),
            None,
        )
        .await;
    server["custom:grade"].clone()
}

/// What follows an unsent edit to `grade` once the member may no longer
/// change the field (ADR 0024 §3), by whichever way that came about: the
/// device shows the server's value, the edit is the member's draft, they
/// are told once, the record's other change went, and nothing is sent for
/// them afterwards.
async fn the_edit_is_handed_back(world: &World, controller: &Controller, id: &str) {
    device_shows_grade(world, controller, id, Some("silver")).await;
    let values = returned_values(world, controller).await;
    assert_eq!(values.len(), 1, "{values:?}");
    assert_eq!(values[0]["custom:grade"]["value"], json!("gold"));
    assert_eq!(
        values[0].as_object().map(serde_json::Map::len),
        Some(1),
        "{values:?}"
    );
    eventually("the record's other change reaches the server", || async {
        let (_, server) = world
            .call(
                world.admin,
                "GET",
                &format!("/objects/custom:account/records/{id}"),
                None,
            )
            .await;
        server["custom:notes"] == json!("Back door")
    })
    .await;
    assert_eq!(server_grade(world, id).await, json!("silver"));
    let (status, notices) = world
        .on_device(controller, "GET", "/drafts/notices", None)
        .await;
    assert_eq!(status, 200, "{notices}");
    assert_eq!(notices["returned"], json!(1), "{notices}");
    assert_eq!(notices["dropped"], json!(0), "{notices}");
    assert_eq!(notices["kept"], json!(0), "{notices}");

    // More syncs count nothing again, and the shell's acknowledgement
    // takes the count off.
    sync_now(controller).await;
    sync_now(controller).await;
    let (_, notices) = world
        .on_device(controller, "GET", "/drafts/notices", None)
        .await;
    assert_eq!(notices["returned"], json!(1), "{notices}");
    let (status, left) = world
        .on_device(
            controller,
            "POST",
            "/drafts/notices",
            Some(json!({"returned": 1})),
        )
        .await;
    assert_eq!(status, 200, "{left}");
    assert_eq!(left["returned"], json!(0), "{left}");
    sync_now(controller).await;
    let (_, notices) = world
        .on_device(controller, "GET", "/drafts/notices", None)
        .await;
    assert_eq!(notices["returned"], json!(0), "{notices}");
    assert_eq!(returned_values(world, controller).await.len(), 1);
}

/// An edit to `grade` and one to `notes`, made on the device and not sent:
/// the loop is not told, so they wait for the next sync.
async fn unsent_edits(world: &World, controller: &Controller, id: &str) {
    let (status, body) = world
        .on_device(
            controller,
            "PATCH",
            &format!("/objects/custom:account/records/{id}"),
            Some(
                json!({"expected_version": 1, "custom:grade": "gold", "custom:notes": "Back door"}),
            ),
        )
        .await;
    assert_eq!(status, 200, "{body}");
}

/// A field is made read-only while the member's edit to it waits unsent on
/// the device. The next sync hands the edit back: nothing of it is sent,
/// then or after the field can be changed again.
#[tokio::test]
async fn an_unsent_edit_to_a_field_made_read_only_is_handed_back_on_the_device() {
    let world = World::new(&[]).await;
    let id = world
        .account(json!({"name": "Acme", "custom:grade": "silver"}))
        .await;
    let controller = world.device(&[]).await;
    device_shows_grade(&world, &controller, &id, Some("silver")).await;
    unsent_edits(&world, &controller, &id).await;
    device_shows_grade(&world, &controller, &id, Some("gold")).await;

    world.grade_needs(json!({"read_only": true})).await;
    sync_now(&controller).await;
    the_edit_is_handed_back(&world, &controller, &id).await;

    world.grade_needs(json!({"read_only": false})).await;
    sync_now(&controller).await;
    sync_now(&controller).await;
    assert_eq!(server_grade(&world, &id).await, json!("silver"));
    device_shows_grade(&world, &controller, &id, Some("silver")).await;
    world.finish(&controller).await;
}

/// A role of the member's loses the field's write permission while their
/// edit waits unsent: no definition moves, and the edit is handed back in
/// the same way. Once the permission is theirs again nothing is sent for
/// them.
#[tokio::test]
async fn an_unsent_edit_is_handed_back_when_a_role_loses_the_write_permission() {
    let world = World::new(&[GRADE_WRITE]).await;
    world
        .grade_needs(json!({"write_permission": GRADE_WRITE}))
        .await;
    let id = world
        .account(json!({"name": "Acme", "custom:grade": "silver"}))
        .await;
    let controller = world.device(&[GRADE_WRITE]).await;
    device_shows_grade(&world, &controller, &id, Some("silver")).await;
    unsent_edits(&world, &controller, &id).await;
    device_shows_grade(&world, &controller, &id, Some("gold")).await;

    world.member_becomes(&[], &[world.role]);
    sync_now(&controller).await;
    the_edit_is_handed_back(&world, &controller, &id).await;
    // The bridge refuses a further change, as the server would.
    let (status, record) = world.device_record(&controller, &id).await;
    assert_eq!(status, 200, "{record}");
    let (status, body) = world
        .on_device(
            &controller,
            "PATCH",
            &format!("/objects/custom:account/records/{id}"),
            Some(json!({"expected_version": record["version"], "custom:grade": "gold"})),
        )
        .await;
    assert_eq!(status, 403, "{body}");

    world.member_becomes(&[GRADE_WRITE], &[world.role]);
    controller.refresh_profile().await.expect("profile");
    sync_now(&controller).await;
    sync_now(&controller).await;
    assert_eq!(server_grade(&world, &id).await, json!("silver"));
    device_shows_grade(&world, &controller, &id, Some("silver")).await;
    world.finish(&controller).await;
}

/// The change feed tells each member their own access version and nothing
/// of anyone else's: two members of one workspace get different values, a
/// member's value follows their own permissions and roles only, and it is
/// the same from one request to the next. A client that does not know the
/// field finds everything else where it was. A device's own bridge sends
/// none.
#[tokio::test]
async fn the_change_feed_names_each_members_own_access_version() {
    let world = World::new(&[GRADE_READ]).await;
    let version = |body: &Value| body["access_version"].as_str().map(str::to_owned);
    let changes = "/objects/changes?limit=1";
    let (status, ada) = world.call(world.member, "GET", changes, None).await;
    assert_eq!(status, 200, "{ada}");
    for field in ["data", "next_after", "head", "metadata_version", "purges"] {
        assert!(ada.get(field).is_some(), "{field} is missing: {ada}");
    }
    let ada = version(&ada).expect("an access version");
    assert_eq!(ada.len(), 32);
    assert!(ada.bytes().all(|byte| byte.is_ascii_hexdigit()));
    // It is the digest of the member's own profile, and of nothing else.
    assert_eq!(
        ada,
        ObjectCaller::new(
            world.workspace,
            world.member,
            set(&[GRADE_READ]),
            vec![world.role]
        )
        .access_version()
    );
    let (_, again) = world.call(world.member, "GET", changes, None).await;
    assert_eq!(version(&again).as_deref(), Some(ada.as_str()));
    let (_, admin) = world.call(world.admin, "GET", changes, None).await;
    let admin = version(&admin).expect("an access version");
    assert_ne!(admin, ada);

    // Another member's role changes, and an administrator changes what
    // every role may do with the object: this member's value stays.
    let other = Uuid::now_v7();
    world.server.members.lock().expect("members").insert(
        other,
        Access {
            permissions: set(&[GRADE_READ]),
            roles: vec![world.role],
        },
    );
    let (_, theirs) = world.call(other, "GET", changes, None).await;
    assert_ne!(version(&theirs).as_deref(), Some(ada.as_str()));
    world.server.members.lock().expect("members").insert(
        other,
        Access {
            permissions: set(&[]),
            roles: Vec::new(),
        },
    );
    world
        .grade_needs(json!({"read_permission": GRADE_READ}))
        .await;
    let (_, after) = world.call(world.member, "GET", changes, None).await;
    assert_eq!(version(&after).as_deref(), Some(ada.as_str()));
    let (_, same_admin) = world.call(world.admin, "GET", changes, None).await;
    assert_eq!(version(&same_admin).as_deref(), Some(admin.as_str()));

    // Their own permissions, then their own roles, change it.
    world.member_becomes(&[], &[world.role]);
    let (_, fewer) = world.call(world.member, "GET", changes, None).await;
    let fewer = version(&fewer).expect("an access version");
    assert_ne!(fewer, ada);
    world.member_becomes(&[], &[]);
    let (_, none) = world.call(world.member, "GET", changes, None).await;
    assert_ne!(version(&none).as_deref(), Some(fewer.as_str()));
    world.member_becomes(&[GRADE_READ], &[world.role]);
    let (_, back) = world.call(world.member, "GET", changes, None).await;
    assert_eq!(version(&back).as_deref(), Some(ada.as_str()));

    // The device's bridge is no sync server.
    let controller = world.device(&[GRADE_READ]).await;
    eventually("the device has synced", || async {
        controller.status().await.last_synced_at.is_some()
    })
    .await;
    let (status, local) = world.on_device(&controller, "GET", changes, None).await;
    assert_eq!(status, 200, "{local}");
    assert!(local.get("access_version").is_none(), "{local}");
    world.finish(&controller).await;
}

/// What a sync brings ends what the lock screen shows (ADR 0054 §4): the
/// member's record in progress is given to someone else on the server, and
/// the device's next sync tells the phone to show nothing.
#[tokio::test]
async fn a_sync_ends_the_activity_of_a_record_the_server_gave_to_someone_else() {
    use platform_device::capabilities::PluginDeclaration;
    use platform_objects::MutationContext;
    const PLUGIN: &str = "platform.fieldservice";
    const VISIT: &str = "platform.fieldservice:visit";
    const ACTIVITY: &str = "platform.fieldservice:visit_in_progress";
    let all = [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION];
    let world = World::new(&all).await;
    let context = || MutationContext::new(Uuid::now_v7());
    let values = |value: Value| value.as_object().cloned().expect("object");
    let manifest = plugin_contract::Manifest::parse_toml(include_str!(
        "../../../plugins/field-service/plugin.toml"
    ))
    .expect("field service manifest");
    let installer = ObjectService::new(
        world.server.store.clone(),
        ObjectCaller::plugin_installer(world.workspace, world.admin, PLUGIN),
    );
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("installed");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("in service");
    let as_member = ObjectService::new(
        world.server.store.clone(),
        ObjectCaller::new(world.workspace, world.member, set(&all), vec![world.role]),
    );
    let job = as_member
        .create_record(
            "platform.fieldservice:job",
            &values(json!({"name": "Boiler job"})),
            context(),
        )
        .await
        .expect("job");
    let now = chrono::Utc::now();
    let visit = as_member
        .create_record(
            VISIT,
            &values(json!({
                "name": "Boiler",
                "platform.fieldservice:job": job.public_id,
                "platform.fieldservice:scheduled_start": now.to_rfc3339(),
                "platform.fieldservice:status": "in_progress",
                "platform.fieldservice:started_at": (now - chrono::Duration::minutes(5)).to_rfc3339(),
            })),
            context(),
        )
        .await
        .expect("visit");

    let controller = world.device(&all).await;
    let mut handle = controller
        .grant(&PluginDeclaration::new("notices", &["device.activity"]).expect("declared"))
        .activity()
        .expect("granted");
    eventually("the device has synced", || async {
        controller.status().await.last_synced_at.is_some()
    })
    .await;
    controller
        .set_activity(Some((ACTIVITY, true)), None)
        .await
        .expect("turned on");
    let first = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if let Some(showing) = handle.changed().await.expect("running") {
                return showing;
            }
        }
    })
    .await
    .expect("the visit in progress is shown");

    // The member's profile changes with the workspace open: the same
    // record keeps its token, so one they swiped away stays away.
    world.member_becomes(
        &[
            OBJECTS_MANAGE_PERMISSION,
            RECORDS_MODIFY_ALL_PERMISSION,
            GRADE_WRITE,
        ],
        &[world.role],
    );
    controller.refresh_profile().await.expect("profile");
    let activity = controller.local_services().activity().clone();
    activity.refresh().await;
    let again = activity.showing().flatten().expect("still shown");
    assert_eq!(again.token, first.token);

    // The server gives the visit to someone else; nothing on the device
    // changes until it syncs.
    as_member
        .change_owner(
            VISIT,
            &visit.public_id,
            world.admin,
            visit.version,
            context(),
        )
        .await
        .expect("reassigned");
    sync_now(&controller).await;
    tokio::time::timeout(Duration::from_secs(20), async {
        while handle.changed().await.expect("running").is_some() {}
    })
    .await
    .expect("the sync ended what the phone shows");
    world.finish(&controller).await;
}

/// Two members of one workspace on one phone, one after the other: the
/// second signs in in the browser, against the server, and starts with
/// reminders off though the first had them on and both have a visit ahead.
/// The first, back again, starts with them off too, in a session of their
/// own.
#[tokio::test]
async fn the_next_member_to_sign_in_starts_with_reminders_off() {
    use platform_device::reminders::Notices;
    const PLUGIN: &str = "platform.fieldservice";
    const REMINDER: &str = "platform.fieldservice:next_visit";
    let everything = [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION];
    let world = World::new(&everything).await;
    let (ada, grace) = (world.member, Uuid::now_v7());
    world.server.members.lock().expect("members").insert(
        grace,
        Access {
            permissions: set(&everything),
            roles: vec![world.role],
        },
    );
    // Field Service on the server, with a visit ahead for each.
    let manifest = plugin_contract::Manifest::parse_toml(include_str!(
        "../../../plugins/field-service/plugin.toml"
    ))
    .expect("manifest");
    let installer = ObjectService::new(
        world.server.store.clone(),
        ObjectCaller::plugin_installer(world.workspace, world.admin, PLUGIN),
    );
    let context = || platform_objects::MutationContext::new(Uuid::now_v7());
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("installed");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("in service");
    // Near enough for its notice to come before the hour's lease runs out.
    let start = (chrono::Utc::now() + chrono::Duration::minutes(75)).to_rfc3339();
    for member in [ada, grace] {
        let (status, job) = world
            .call(
                member,
                "POST",
                "/objects/platform.fieldservice:job/records",
                Some(json!({"name": "Job"})),
            )
            .await;
        assert_eq!(status, 201, "{job}");
        let (status, visit) = world
            .call(
                member,
                "POST",
                "/objects/platform.fieldservice:visit/records",
                Some(json!({
                    "name": "Visit",
                    "platform.fieldservice:job": job["id"],
                    "platform.fieldservice:scheduled_start": start,
                })),
            )
            .await;
        assert_eq!(status, 201, "{visit}");
    }

    let vault = Arc::new(MemoryVault::default());
    let controller = world.device_keeping(&everything, vault.clone()).await;
    let reminders = controller.local_services().reminders().clone();
    let offered = || async {
        reminders.refresh().await;
        reminders.offers(REMINDER)
    };
    let turn_on = || async {
        controller
            .change_reminder_settings(|kept| Ok(kept.clone().turned(REMINDER, true)))
            .await
            .expect("saved");
    };
    let holds = |count: usize| {
        let reminders = reminders.clone();
        move || {
            let reminders = reminders.clone();
            async move {
                reminders.refresh().await;
                reminders
                    .notices()
                    .is_some_and(|notices| notices.pending.len() == count)
            }
        }
    };
    eventually("the first member is offered it", offered).await;
    turn_on().await;
    eventually("the phone holds the first member's notice", holds(1)).await;
    let first = reminders.notices().expect("known").pending.remove(0);
    let session = reminders.whose().expect("open");

    for (member, name) in [(grace, "the second member"), (ada, "the first again")] {
        controller.sign_out().await;
        assert_eq!(reminders.notices(), Some(Notices::default()), "{name}");
        *world.server.signs_in.lock().expect("signs in") = member;
        controller
            .start_sign_in(&format!(
                "http://{}/workspaces/{}",
                world.address, world.workspace
            ))
            .expect("started");
        eventually("signed in", || async {
            let status = controller.status().await;
            assert_eq!(status.notice, None, "{name}");
            status.phase == Phase::Ready
        })
        .await;
        let kept = vault.load().await.expect("vault").expect("a session");
        assert_eq!(kept.profile.member.id, member, "{name}");
        // Offered, off, and nothing held though they have a visit ahead.
        eventually("the member is offered it", offered).await;
        assert!(kept.reminders.is_default(), "{name}");
        assert!(controller.reminder_settings().is_default(), "{name}");
        assert_eq!(reminders.notices(), Some(Notices::default()), "{name}");
        assert_ne!(reminders.whose(), Some(session), "{name}");
        turn_on().await;
        eventually("the phone holds their own notice", holds(1)).await;
        let theirs = reminders.notices().expect("known").pending.remove(0);
        assert_ne!(theirs.id, first.id, "{name}");
    }
    controller.sign_out().await;
    world.finish(&controller).await;
}

/// Opening a synced workspace takes the names the app carries, so the
/// member's language needs nothing from the server (ADR 0042 §4).
#[tokio::test]
async fn a_synced_workspace_opens_with_the_names_the_app_carries() {
    let world = World::new(&[]).await;
    let mut sales =
        plugin_contract::Manifest::parse_toml(include_str!("../../../plugins/sales/plugin.toml"))
            .expect("Sales");
    sales.translations = Default::default();
    let installer = ObjectService::new(
        Arc::new(SqliteObjectStore::new(world.server_files.clone())),
        ObjectCaller::plugin_installer(world.workspace, world.admin, "platform.sales"),
    );
    let context = || MutationContext::new(Uuid::now_v7());
    installer
        .install_plugin_objects(&sales, context())
        .await
        .expect("installed");
    installer
        .resume_plugin_objects("platform.sales", context())
        .await
        .expect("in service");
    let (status, body) = world
        .call(
            world.admin,
            "PUT",
            &format!("/objects/platform.sales:lead/permissions/{}", world.role),
            Some(json!({"read": true})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let controller = world.device(&[]).await;
    let label = |language: &'static str| {
        let bridge = controller.bridge().expect("the replica is open");
        let request = http::Request::builder()
            .uri(format!(
                "/api/v1/workspaces/{}/objects/platform.sales:lead",
                world.workspace
            ))
            .header("accept-language", language)
            .body(Vec::new())
            .expect("request");
        async move {
            let response = bridge.handle(request).await;
            serde_json::from_slice::<Value>(response.body()).expect("json")["label"].clone()
        }
    };
    eventually("the object arrives", || async {
        label("en").await == "Lead"
    })
    .await;
    assert_eq!(label("pt-PT").await, "Potencial cliente");
    world.finish(&controller).await;
}
