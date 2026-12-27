//! The local command bridge end to end (ADR 0024 §5). The server is the
//! object routes the workspace API serves (`platform-objects-http`), over a
//! SQLite workspace and behind a stand-in for its authentication, on a local
//! port; the device syncs from it with the real HTTP transport, and the shell's
//! requests go through `Bridge::handle` with the same paths and bodies as
//! `apps/web/src/objects/api.ts`.

use async_trait::async_trait;
use axum::extract::Request;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use platform_device::{Bridge, DeviceHost, Member, Workspace};
use platform_objects::store::sqlite::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::*;
use platform_objects_http::{Caller, ObjectsHost};
use platform_storage::sqlite::SqliteTenantDatabases;
use platform_sync::{AccessToken, HttpTransport, SyncClient, SyncError};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tower_http::request_id::{MakeRequestUuid, SetRequestIdLayer};
use uuid::Uuid;

const ACCOUNT: &str = "custom:account";

fn context() -> MutationContext {
    MutationContext::new(Uuid::now_v7())
}

/// The server: every member's engine over one SQLite workspace.
#[derive(Clone)]
struct Server {
    store: Arc<dyn ObjectStore>,
    roles: Arc<BTreeMap<Uuid, Vec<Uuid>>>,
}

#[async_trait]
impl ObjectsHost for Server {
    async fn engine(&self, caller: &Caller) -> Result<ObjectService, Response> {
        let roles = self.roles.get(&caller.user_id).cloned().unwrap_or_default();
        Ok(ObjectService::new(
            self.store.clone(),
            ObjectCaller::new(
                caller.tenant_id,
                caller.user_id,
                caller.permissions.clone(),
                roles,
            ),
        ))
    }

    async fn name_users(&self, _tenant_id: Uuid, _value: &mut Value) {}

    async fn workspace_roles(&self, _tenant_id: Uuid) -> Result<BTreeMap<Uuid, String>, Response> {
        Ok(BTreeMap::new())
    }

    async fn member_names(&self, _tenant_id: Uuid, _users: &[Uuid]) -> BTreeMap<Uuid, String> {
        BTreeMap::new()
    }

    async fn is_member(&self, _tenant_id: Uuid, _user_id: Uuid) -> Result<bool, Response> {
        Ok(true)
    }
}

/// The access token is the member's id; the workspace is the path's.
async fn authenticate(mut request: Request, next: Next) -> Response {
    let user = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(|value| Uuid::parse_str(value).ok());
    let tenant = request
        .uri()
        .path()
        .strip_prefix("/api/v1/workspaces/")
        .and_then(|rest| rest.split('/').next())
        .and_then(|value| Uuid::parse_str(value).ok());
    let (Some(user_id), Some(tenant_id)) = (user, tenant) else {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    };
    // Tests that act as an administrator, or as a device whose token the
    // server verified, say so in their own headers.
    let (permissions, device) = {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        let permissions: BTreeSet<String> = header("x-test-permissions")
            .map(|list| list.split(',').map(str::to_owned).collect())
            .unwrap_or_default();
        let device = header("x-test-device").and_then(|value| Uuid::parse_str(&value).ok());
        (permissions, device)
    };
    request.extensions_mut().insert(Caller {
        tenant_id,
        user_id,
        permissions,
        source: platform_objects::MutationSource::device(device),
        language: None,
    });
    next.run(request).await
}

struct Token(Uuid);

#[async_trait]
impl AccessToken for Token {
    async fn access_token(&self) -> Result<String, SyncError> {
        Ok(self.0.to_string())
    }
}

struct World {
    _directories: (tempfile::TempDir, tempfile::TempDir),
    /// Every workspace file the test opens, closed by [`World::finish`].
    files: Vec<Arc<SqliteTenantDatabases>>,
    workspace: Uuid,
    member_id: Uuid,
    colleague: Uuid,
    role: Uuid,
    admin: ObjectService,
    /// The server's store, for the platform's own jobs.
    server_store: Arc<dyn ObjectStore>,
    client: SyncClient<HttpTransport>,
    bridge: Bridge,
    device_files: Arc<SqliteTenantDatabases>,
    /// The server's routes, for requests the device does not make.
    server: axum::Router,
    /// What the server's `/me/appearance` keeps for the member.
    server_appearance: Arc<std::sync::Mutex<Value>>,
}

impl World {
    /// Closes every workspace file before the test ends, so no connection
    /// is still closing on its own thread when the test process exits.
    async fn finish(&self) {
        for files in &self.files {
            files.close_all().await;
        }
    }

    async fn new() -> Self {
        let server_directory = tempfile::tempdir().expect("server dir");
        let server_files = Arc::new(SqliteTenantDatabases::new(
            server_directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(server_files.clone()));
        let workspace = Uuid::now_v7();
        let admin = ObjectService::new(
            store.clone(),
            ObjectCaller::new(
                workspace,
                Uuid::now_v7(),
                [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                Vec::new(),
            ),
        );
        let role = Uuid::now_v7();
        admin
            .create_object(
                CreateObject {
                    name: "account".into(),
                    label: "Account".into(),
                    plural_label: "Accounts".into(),
                    description: None,
                    name_label: None,
                    sharing_model: Some(SharingModel::Private),
                    grant_hierarchy: None,
                    track_history: None,
                    searchable: None,
                    in_navigation: Some(true),
                    notes_enabled: None,
                },
                context(),
            )
            .await
            .expect("object");
        admin
            .create_field(
                ACCOUNT,
                CreateField {
                    name: "notes".into(),
                    label: "Notes".into(),
                    field_type: FieldType::Text,
                    description: None,
                    required: false,
                    unique: false,
                    indexed: false,
                    searchable: false,
                    track_history: false,
                    max_length: None,
                    scale: None,
                    options: Vec::new(),
                    default_value: None,
                    reference_object: None,
                    reference_objects: None,
                    delete_behaviour: None,
                    hierarchy: false,
                    shown_for: None,
                    extensible: false,
                    formula: None,
                    formula_type: None,
                    rollup: None,
                    lookup_filter: None,
                    read_permission: None,
                    write_permission: None,
                    governance: Default::default(),
                    read_only: false,
                    plugin_settings: None,
                },
                context(),
            )
            .await
            .expect("field");
        // An indexed date-time, for the web calendar's range query (#357).
        admin
            .create_field(
                ACCOUNT,
                CreateField {
                    name: "visit_at".into(),
                    label: "Visit at".into(),
                    field_type: FieldType::DateTime,
                    description: None,
                    required: false,
                    unique: false,
                    indexed: true,
                    searchable: false,
                    track_history: false,
                    max_length: None,
                    scale: None,
                    options: Vec::new(),
                    default_value: None,
                    reference_object: None,
                    reference_objects: None,
                    delete_behaviour: None,
                    hierarchy: false,
                    shown_for: None,
                    extensible: false,
                    formula: None,
                    formula_type: None,
                    rollup: None,
                    lookup_filter: None,
                    read_permission: None,
                    write_permission: None,
                    governance: Default::default(),
                    read_only: false,
                    plugin_settings: None,
                },
                context(),
            )
            .await
            .expect("date-time field");
        admin
            .set_object_permission(
                ACCOUNT,
                role,
                AccessFlags {
                    read: true,
                    create: true,
                    edit: true,
                    delete: true,
                    ..AccessFlags::default()
                },
                context(),
            )
            .await
            .expect("grant");
        let member_id = Uuid::now_v7();
        // The member owns one account on the server.
        ObjectService::new(
            store.clone(),
            ObjectCaller::new(workspace, member_id, BTreeSet::new(), vec![role]),
        )
        .create_record(
            ACCOUNT,
            json!({"name": "Acme"}).as_object().expect("values"),
            context(),
        )
        .await
        .expect("record");

        let server_store = store.clone();
        let server = Server {
            store,
            roles: Arc::new(BTreeMap::from([(member_id, vec![role])])),
        };
        // The member directory, as the API's `GET /users` and `/roles` list it.
        let colleague = Uuid::now_v7();
        let users = json!({"data": [
            {"id": member_id, "name": "Ada Lovelace", "manager_id": null},
            {"id": colleague, "name": "Grace Hopper", "manager_id": null},
        ], "can_manage": false});
        let roles = json!({"data": [{"id": role, "name": "Sales"}]});
        // The member's appearance, as the API's `/me/appearance` keeps it.
        let server_appearance = Arc::new(std::sync::Mutex::new(
            json!({"chosen": false, "theme": null, "mode": "system"}),
        ));
        let (read, write) = (server_appearance.clone(), server_appearance.clone());
        let app = platform_objects_http::routes::<Server>()
            .route(
                "/api/v1/workspaces/:workspace_id/me/appearance",
                axum::routing::get(move || {
                    let read = read.clone();
                    async move { axum::Json(read.lock().expect("appearance").clone()) }
                })
                .put(move |axum::Json(change): axum::Json<Value>| {
                    let write = write.clone();
                    async move {
                        let kept = json!({"chosen": true, "theme": change["theme"], "mode": change["mode"]});
                        *write.lock().expect("appearance") = kept.clone();
                        axum::Json(kept)
                    }
                }),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/users",
                axum::routing::get(move || async move { axum::Json(users) }),
            )
            .route(
                "/api/v1/workspaces/:workspace_id/roles",
                axum::routing::get(move || async move { axum::Json(roles) }),
            )
            .layer(middleware::from_fn(authenticate))
            .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
            .with_state(server);
        let server_app = app.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move { axum::serve(listener, app).await });

        // The device: its own SQLite directory, whose workspace is the
        // server's.
        let device_directory = tempfile::tempdir().expect("device dir");
        // The replica is encrypted, as on a phone.
        let device_files = platform_device::device_databases(
            device_directory.path(),
            Arc::new(platform_device::MemoryKeys::new()),
        );
        let device_store: Arc<dyn ObjectStore> =
            Arc::new(SqliteObjectStore::new(device_files.clone()));
        let engine = ObjectService::new(
            device_store,
            ObjectCaller::new(workspace, member_id, BTreeSet::new(), vec![role]),
        )
        .with_replica()
        .with_client_ids();
        let transport = HttpTransport::new(
            format!("http://{address}"),
            workspace,
            Arc::new(Token(member_id)),
        )
        .expect("transport");
        let client = SyncClient::new(engine.clone(), transport);
        client
            .engine()
            .set_offline_limit(3_600)
            .await
            .expect("offline limit");
        client.sync_once(context()).await.expect("first sync");
        let bridge = Bridge::new(DeviceHost::new(
            engine,
            Member {
                display_name: "Ada Lovelace".into(),
                email: Some("ada@example.org".into()),
                // An administrator on the server; on the device only the
                // record changes that sync are open to them.
                permissions: [OBJECTS_MANAGE_PERMISSION, REPORTS_MANAGE_PERMISSION]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                roles: BTreeSet::from(["Sales".to_owned()]),
            },
            Workspace {
                name: "Analytical Engines".into(),
            },
        ));
        Self {
            _directories: (server_directory, device_directory),
            files: vec![server_files.clone(), device_files.clone()],
            workspace,
            member_id,
            colleague,
            role,
            admin,
            server_store,
            client,
            bridge,
            device_files,
            server: server_app,
            server_appearance,
        }
    }

    /// A request straight to the server, as `user`, with test headers.
    async fn server_call(
        &self,
        user: Uuid,
        headers: &[(&str, String)],
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        use tower::ServiceExt;
        let mut request = http::Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {user}"));
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        let body = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                axum::body::Body::from(serde_json::to_vec(&body).expect("body"))
            }
            None => axum::body::Body::empty(),
        };
        let response = self
            .server
            .clone()
            .oneshot(request.body(body).expect("request"))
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

    fn path(&self, rest: &str) -> String {
        format!("/api/v1/workspaces/{}{rest}", self.workspace)
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let mut request = http::Request::builder().method(method).uri(path);
        let bytes = match body {
            Some(body) => {
                request = request.header("content-type", "application/json");
                serde_json::to_vec(&body).expect("body")
            }
            None => Vec::new(),
        };
        let response = self
            .bridge
            .handle(request.body(bytes).expect("request"))
            .await;
        let status = response.status().as_u16();
        let value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).expect("JSON response")
        };
        (status, value)
    }
}

#[tokio::test]
async fn the_shell_reaches_the_replica_through_the_bridge() {
    let world = World::new().await;

    // The shell's first requests: who, which workspace, what navigation.
    let (status, me) = world.call("GET", "/api/v1/me", None).await;
    assert_eq!(status, 200, "{me}");
    assert_eq!(me["user"]["id"], json!(world.member_id));
    assert_eq!(me["user"]["display_name"], "Ada Lovelace");
    let (status, workspaces) = world.call("GET", "/api/v1/workspaces", None).await;
    assert_eq!(status, 200, "{workspaces}");
    assert_eq!(workspaces["data"][0]["id"], json!(world.workspace));
    assert_eq!(workspaces["data"][0]["name"], "Analytical Engines");
    let (status, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(status, 200, "{ui}");
    let navigation: Vec<&str> = ui["navigation"]
        .as_array()
        .expect("navigation")
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert!(navigation.contains(&"objects.custom:account"), "{ui}");
    assert!(ui["revision"].as_str().is_some(), "{ui}");
    assert_eq!(
        ui["permissions"],
        json!([]),
        "server-only actions hidden: {ui}"
    );

    // Definitions came down with the first sync.
    let (status, objects) = world.call("GET", &world.path("/objects"), None).await;
    assert_eq!(status, 200, "{objects}");
    assert!(objects["data"]
        .as_array()
        .expect("objects")
        .iter()
        .any(|object| object["api_name"] == ACCOUNT));
    let (status, account) = world
        .call("GET", &world.path("/objects/custom:account"), None)
        .await;
    assert_eq!(status, 200, "{account}");
    assert!(account["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .any(|field| field["api_name"] == "custom:notes"));

    // Records: the synced one, then one made on the device.
    let (status, page) = world
        .call("GET", &world.path("/objects/custom:account/records"), None)
        .await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["data"][0]["name"], "Acme");
    assert_eq!(page["data"][0]["owner"]["name"], "Ada Lovelace");

    // The offline directory the first sync took: members for the owner and
    // share pickers, roles for object permissions.
    let (status, users) = world.call("GET", &world.path("/users"), None).await;
    assert_eq!(status, 200, "{users}");
    let names: BTreeMap<String, String> = users["data"]
        .as_array()
        .expect("members")
        .iter()
        .map(|user| {
            (
                user["id"].as_str().unwrap_or_default().to_owned(),
                user["name"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        names[&world.colleague.to_string()],
        "Grace Hopper",
        "{users}"
    );
    assert_eq!(names[&world.member_id.to_string()], "Ada Lovelace");
    let (status, roles) = world.call("GET", &world.path("/roles"), None).await;
    assert_eq!(status, 200, "{roles}");
    assert_eq!(roles["data"], json!([{"id": world.role, "name": "Sales"}]));
    // User records, from the same directory: the member's own in full but
    // for what only the server knows (reporting line, joining date), and
    // a colleague's name alone. Fields the device does not know are left
    // out rather than shown as empty.
    let (status, me) = world
        .call(
            "GET",
            &world.path(&format!("/users/{}", world.member_id)),
            None,
        )
        .await;
    assert_eq!(status, 200, "{me}");
    assert_eq!(
        me,
        json!({
            "id": world.member_id,
            "name": "Ada Lovelace",
            "email": "ada@example.org",
            "roles": ["Sales"],
        })
    );
    let (status, colleague) = world
        .call(
            "GET",
            &world.path(&format!("/users/{}", world.colleague)),
            None,
        )
        .await;
    assert_eq!(status, 200, "{colleague}");
    assert_eq!(
        colleague,
        json!({"id": world.colleague, "name": "Grace Hopper"})
    );
    let (status, stranger) = world
        .call(
            "GET",
            &world.path(&format!("/users/{}", Uuid::now_v7())),
            None,
        )
        .await;
    assert_eq!(status, 404, "{stranger}");
    assert_eq!(stranger["code"], "resource.unavailable", "{stranger}");
    let (status, created) = world
        .call(
            "POST",
            &world.path("/objects/custom:account/records"),
            Some(json!({"name": "Globex"})),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    let id = created["id"].as_str().expect("id").to_owned();
    let record = world.path(&format!("/objects/custom:account/records/{id}"));
    let version = created["version"].as_i64().expect("version");
    let (status, updated) = world
        .call(
            "PATCH",
            &record,
            Some(json!({"expected_version": version, "custom:notes": "met at the fair"})),
        )
        .await;
    assert_eq!(status, 200, "{updated}");
    assert_eq!(updated["custom:notes"], "met at the fair");
    let (status, conflict) = world
        .call(
            "PATCH",
            &record,
            Some(json!({"expected_version": version, "custom:notes": "stale"})),
        )
        .await;
    assert_eq!(status, 409, "{conflict}");
    assert_eq!(conflict["code"], "records.version_conflict");
    let (status, queried) = world
        .call(
            "GET",
            &world.path(
                "/query?q=SELECT%20name%20FROM%20custom%3Aaccount%20WHERE%20name%20%3D%20%27Globex%27",
            ),
            None,
        )
        .await;
    assert_eq!(status, 200, "{queried}");
    assert_eq!(
        queried["data"].as_array().map(Vec::len),
        Some(1),
        "{queried}"
    );
    // The web calendar (#357) on the replica: a move is an update with
    // the version, and the range query finds the record on its new day.
    let (status, moved) = world
        .call(
            "PATCH",
            &record,
            Some(json!({"expected_version": version + 1, "custom:visit_at": "2026-12-09T08:30:00.000Z"})),
        )
        .await;
    assert_eq!(status, 200, "{moved}");
    let calendar = |from: &str, to: &str| {
        format!(
            "/query?q=SELECT%20name%2C%20version%2C%20custom%3Avisit_at%20AS%20calendar_value%20FROM%20custom%3Aaccount%20\
             WHERE%20custom%3Avisit_at%20%3E%3D%20{from}%20AND%20custom%3Avisit_at%20%3C%20{to}%20ORDER%20BY%20custom%3Avisit_at%20ASC&page_size=200"
        )
    };
    let (status, week) = world
        .call(
            "GET",
            &world.path(&calendar(
                "2026-12-06T23%3A00%3A00.000Z",
                "2026-12-13T23%3A00%3A00.000Z",
            )),
            None,
        )
        .await;
    assert_eq!(status, 200, "{week}");
    assert_eq!(week["data"][0]["name"], "Globex", "{week}");
    assert_eq!(week["data"][0]["version"], json!(version + 2), "{week}");
    assert_eq!(
        week["data"][0]["calendar_value"], "2026-12-09T08:30:00.000000Z",
        "{week}"
    );
    assert_eq!(week["data"].as_array().map(Vec::len), Some(1), "{week}");
    let (status, next) = world
        .call(
            "GET",
            &world.path(&calendar(
                "2026-12-13T23%3A00%3A00.000Z",
                "2026-12-20T23%3A00%3A00.000Z",
            )),
            None,
        )
        .await;
    assert_eq!(status, 200, "{next}");
    assert_eq!(next["data"].as_array().map(Vec::len), Some(0), "{next}");

    // A form's check of a typed value answers from the replica's
    // definitions, as the server would.
    let check = world.path("/objects/custom:account/fields/custom:notes/check");
    let (status, checked) = world
        .call("POST", &check, Some(json!({"value": "  met at the fair "})))
        .await;
    assert_eq!(status, 200, "{checked}");
    assert_eq!(checked, json!({"value": "met at the fair"}));
    let (status, refused) = world.call("POST", &check, Some(json!({"value": 12}))).await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "records.value_type");

    // Changes only the server makes are refused, not stranded on the
    // device.
    for (method, path, body) in [
        (
            "POST",
            "/objects",
            json!({"name": "lead", "label": "Lead", "plural_label": "Leads"}),
        ),
        (
            "POST",
            "/objects/custom:account/fields",
            json!({"name": "tier", "label": "Tier", "field_type": "text"}),
        ),
        (
            "POST",
            "/bulk",
            json!({"object": ACCOUNT, "operation": "insert"}),
        ),
        (
            "PUT",
            &format!(
                "/objects/custom:account/records/{id}/sharing/user/{}",
                Uuid::now_v7()
            ),
            json!({"access": "read"}),
        ),
        // The workspace settings are the server's to change; the sync
        // brings them.
        (
            "PUT",
            "/objects/workspace-settings",
            json!({"time_zone": "Asia/Tokyo", "expected_version": 0}),
        ),
        // The record draft expiry is the server's to set (ADR 0036 §9).
        (
            "PUT",
            "/objects/draft-settings",
            json!({"expiry_days": 30, "expected_version": 0}),
        ),
        // A member's arrangement of Today is the server's until synced
        // devices carry it (ADR 0048 §10, slice 5).
        (
            "PUT",
            "/apps/platform.sales:sales/layout",
            json!({"widgets": [], "hidden": []}),
        ),
        // What deleting a field takes along: a replica does not hold every
        // record, so only the server can count it (ADR 0055 §5).
        (
            "GET",
            "/objects/custom:account/fields/custom:tier/delete/preview",
            json!({}),
        ),
        ("GET", "/apps/platform.sales:sales/layout", json!({})),
        ("GET", "/apps/platform.sales:sales/widgets", json!({})),
        (
            "POST",
            "/apps/platform.sales:sales/widgets",
            json!({"kind": "count", "label": "x", "query": "SELECT COUNT() FROM platform.sales:opportunity"}),
        ),
    ] {
        let (status, refused) = world.call(method, &world.path(path), Some(body)).await;
        assert_eq!(status, 403, "{method} {path}: {refused}");
        assert_eq!(refused["code"], "sync.server_only", "{method} {path}");
    }
    // Reading it answers from the replica, and the bridge's contributions
    // name the replica as the drafts store with that expiry (ADR 0036 §10).
    let (status, settings) = world
        .call("GET", &world.path("/objects/draft-settings"), None)
        .await;
    assert_eq!(status, 200, "{settings}");
    assert_eq!(settings["expiry_days"], 7);
    let (_, contributions) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(contributions["drafts"]["store"], "host", "{contributions}");
    assert_eq!(contributions["drafts"]["expiry_days"], 7, "{contributions}");
    let (status, objects) = world.call("GET", &world.path("/objects"), None).await;
    assert_eq!(
        objects["data"].as_array().map(Vec::len),
        Some(1),
        "{status} {objects}"
    );

    // Another workspace is concealed, as on the server; the change stream
    // is the server's.
    let (status, other) = world
        .call(
            "GET",
            &format!("/api/v1/workspaces/{}/objects", Uuid::now_v7()),
            None,
        )
        .await;
    assert_eq!(status, 404, "{other}");
    assert_eq!(other["code"], "workspace.not_found");
    let (status, stream) = world
        .call("GET", &world.path("/objects/changes/stream"), None)
        .await;
    assert_eq!(status, 404, "{stream}");

    // Nothing the member wrote is readable in the replica's files.
    let path = world.device_files.path_for(world.workspace);
    let mut on_disk = std::fs::read(&path).expect("replica file");
    let mut wal = path.into_os_string();
    wal.push("-wal");
    on_disk.extend(std::fs::read(&wal).unwrap_or_default());
    assert!(
        !on_disk
            .windows(b"met at the fair".len())
            .any(|window| window == b"met at the fair"),
        "plaintext in the replica"
    );

    // The edit made through the bridge reaches the server on the next sync.
    let report = world.client.sync_once(context()).await.expect("sync");
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    let on_server = world
        .admin
        .list_records(ACCOUNT, Default::default())
        .await
        .expect("server records")
        .records;
    let globex = on_server
        .iter()
        .find(|record| record.name == "Globex")
        .expect("pushed");
    assert_eq!(
        globex.values.get("custom:notes"),
        Some(&json!("met at the fair"))
    );
    world.finish().await;
}

#[tokio::test]
async fn the_members_appearance_reaches_the_device_and_goes_back() {
    let world = World::new().await;
    let path = world.path("/me/appearance");
    let unchosen = json!({"chosen": false, "theme": null, "mode": "system"});
    let (status, read) = world.call("GET", &path, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read, unchosen);

    // Chosen in a browser: the next sync brings it.
    *world.server_appearance.lock().expect("appearance") =
        json!({"chosen": true, "theme": "platform.themes:avo", "mode": "light"});
    world.client.sync_once(context()).await.expect("sync");
    let (_, read) = world.call("GET", &path, None).await;
    assert_eq!(
        read,
        json!({"chosen": true, "theme": "platform.themes:avo", "mode": "light"})
    );

    // Chosen on the phone: answered at once, sent with the next sync.
    let (status, chosen) = world
        .call(
            "PUT",
            &path,
            Some(json!({"theme": "platform.themes:tuga", "mode": "dark"})),
        )
        .await;
    assert_eq!(status, 200, "{chosen}");
    assert_eq!(
        chosen,
        json!({"chosen": true, "theme": "platform.themes:tuga", "mode": "dark"})
    );
    assert_eq!(world.call("GET", &path, None).await.1, chosen);
    world.client.sync_once(context()).await.expect("sync");
    assert_eq!(*world.server_appearance.lock().expect("appearance"), chosen);

    // A bad choice is refused as the server refuses it.
    for bad in [
        json!({"theme": "tuga;color:red", "mode": "dark"}),
        json!({"theme": null, "mode": "sepia"}),
        json!({"mode": "dark"}),
        json!({"theme": null, "mode": "dark", "user_id": world.colleague}),
    ] {
        let (status, refused) = world.call("PUT", &path, Some(bad.clone())).await;
        assert_eq!(status, 400, "{bad}");
        assert_eq!(refused["code"], "appearance.invalid", "{bad}");
    }
    assert_eq!(world.call("GET", &path, None).await.1, chosen);

    // A locked replica answers nothing, as for the rest of the workspace.
    world
        .client
        .engine()
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    let (status, locked) = world.call("GET", &path, None).await;
    assert_eq!(status, 409, "{locked}");
    assert_eq!(locked["code"], "sync.lease_expired");
    let (status, features) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(
        (status, &features["code"]),
        (409, &json!("sync.lease_expired"))
    );
    world.finish().await;
}

#[tokio::test]
async fn an_expired_lease_answers_as_the_server_would() {
    let world = World::new().await;
    world
        .client
        .engine()
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    let (status, locked) = world
        .call("GET", &world.path("/objects/custom:account/records"), None)
        .await;
    assert_eq!(status, 409, "{locked}");
    assert_eq!(locked["code"], "sync.lease_expired");
    let (status, hidden) = world.call("GET", &world.path("/users"), None).await;
    assert_eq!(status, 409, "{hidden}");
    assert_eq!(hidden["code"], "sync.lease_expired");
    // The next sync that reaches the server unlocks it.
    world.client.sync_once(context()).await.expect("sync");
    let (status, page) = world
        .call("GET", &world.path("/objects/custom:account/records"), None)
        .await;
    assert_eq!(status, 200, "{page}");
    world.finish().await;
}

fn quick_action(value: Value) -> CreateQuickAction {
    serde_json::from_value(value).expect("quick action")
}

#[tokio::test]
async fn quick_actions_reach_the_device_and_run_offline() {
    let world = World::new().await;
    // A self-lookup, so an account's create action makes another account.
    world
        .admin
        .create_field(
            ACCOUNT,
            CreateField {
                name: "parent".into(),
                label: "Parent".into(),
                field_type: FieldType::Lookup,
                description: None,
                required: false,
                unique: false,
                indexed: false,
                searchable: false,
                track_history: false,
                max_length: None,
                scale: None,
                options: Vec::new(),
                default_value: None,
                reference_object: Some(ACCOUNT.into()),
                reference_objects: None,
                delete_behaviour: None,
                hierarchy: false,
                shown_for: None,
                extensible: false,
                formula: None,
                formula_type: None,
                rollup: None,
                lookup_filter: None,
                read_permission: None,
                write_permission: None,
                governance: Default::default(),
                read_only: false,
                plugin_settings: None,
            },
            context(),
        )
        .await
        .expect("parent field");
    for action in [
        json!({"name": "add_branch", "label": "Add branch", "kind": "create",
               "target_object": ACCOUNT, "target_field": "custom:parent",
               "fields": ["name"], "presets": {"custom:notes": "branch office"}}),
        json!({"name": "note", "label": "Note", "kind": "update", "fields": ["custom:notes"]}),
    ] {
        world
            .admin
            .create_quick_action(ACCOUNT, quick_action(action), context())
            .await
            .expect("quick action");
    }

    // The actions moved the metadata version, so the next sync takes them.
    let report = world.client.sync_once(context()).await.expect("sync");
    let definitions = report.definitions.expect("definitions refreshed");
    assert_eq!(
        definitions.quick_actions,
        vec!["custom:account.add_branch", "custom:account.note"],
        "{definitions:?}"
    );
    assert!(definitions.deferred_quick_actions.is_empty());

    // The shell lists them over the bridge, with the server's shape.
    let actions_path = world.path("/objects/custom:account/quick-actions");
    let (status, listed) = world.call("GET", &actions_path, None).await;
    assert_eq!(status, 200, "{listed}");
    let names: Vec<&str> = listed["data"]
        .as_array()
        .expect("actions")
        .iter()
        .filter_map(|action| action["name"].as_str())
        .collect();
    assert_eq!(names, ["add_branch", "note"], "{listed}");
    let add_branch = &listed["data"][0];
    assert_eq!(add_branch["kind"], "create");
    assert_eq!(add_branch["target_object"], ACCOUNT);
    assert_eq!(add_branch["target_field"], "custom:parent");
    assert_eq!(
        add_branch["presets"],
        json!({"custom:notes": "branch office"})
    );

    // Running the create action is the ordinary create, as the shell sends
    // it: the form's fields, the presets and the reference to this record.
    let (_, page) = world
        .call("GET", &world.path("/objects/custom:account/records"), None)
        .await;
    let acme = page["data"][0]["id"].as_str().expect("acme").to_owned();
    let mut values = add_branch["presets"].clone();
    values["name"] = json!("Acme Paris");
    values["custom:parent"] = json!(acme);
    let (status, created) = world
        .call(
            "POST",
            &world.path("/objects/custom:account/records"),
            Some(values),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    assert_eq!(created["custom:notes"], "branch office");
    assert_eq!(created["custom:parent"], json!(acme));
    let branch = created["id"].as_str().expect("id").to_owned();

    // The actions themselves are the server's to change.
    let (status, refused) = world
        .call(
            "POST",
            &actions_path,
            Some(json!({"name": "mine", "label": "Mine", "kind": "update", "fields": ["name"]})),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "sync.server_only");

    // The record pushes like any local write, and the server checks it.
    let report = world.client.sync_once(context()).await.expect("push");
    assert!(
        !report.pushed.is_empty() && report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    let on_server = world
        .admin
        .get_record(ACCOUNT, &branch, false)
        .await
        .expect("pushed");
    assert_eq!(
        on_server.values.get("custom:notes"),
        Some(&json!("branch office"))
    );
    assert_eq!(on_server.values.get("custom:parent"), Some(&json!(acme)));

    // An action the server deletes leaves the device with the next sync.
    let note = world
        .admin
        .quick_actions(ACCOUNT)
        .await
        .expect("server actions")
        .into_iter()
        .find(|action| action.name == "note")
        .expect("note");
    world
        .admin
        .delete_quick_action(ACCOUNT, "note", note.version, context())
        .await
        .expect("delete");
    let report = world.client.sync_once(context()).await.expect("sync");
    assert_eq!(
        report.definitions.expect("definitions").quick_actions,
        vec!["custom:account.note"]
    );
    let (_, listed) = world.call("GET", &actions_path, None).await;
    assert_eq!(listed["data"].as_array().map(Vec::len), Some(1), "{listed}");
    world.finish().await;
}

#[tokio::test]
async fn the_assistant_policy_reaches_the_device_and_guards_pushed_writes() {
    let world = World::new().await;
    let member = world.member_id;
    let admin = Uuid::now_v7();
    let manage = [("x-test-permissions", OBJECTS_MANAGE_PERMISSION.to_owned())];
    let workspace_path = world.path("/objects/assistant-policy");
    let account_path = world.path("/objects/custom:account/assistant-policy");

    // Everything is off; any member reads it, only administrators change it.
    let (status, policy) = world
        .server_call(member, &[], "GET", &workspace_path, None)
        .await;
    assert_eq!(status, 200, "{policy}");
    assert_eq!(policy["enabled"], false);
    assert_eq!(policy["version"], 0);
    assert_eq!(policy["objects"][0]["object"], ACCOUNT);
    assert_eq!(policy["objects"][0]["exposed"], false);
    assert_eq!(policy["objects"][0]["excluded_fields"], json!([]));
    let (status, refused) = world
        .server_call(
            member,
            &[],
            "PATCH",
            &workspace_path,
            Some(json!({"expected_version": 0, "enabled": true})),
        )
        .await;
    assert_eq!(
        (status, refused["code"].clone()),
        (403, json!("auth.permission_denied"))
    );
    let (status, refused) = world
        .server_call(
            member,
            &[],
            "PATCH",
            &account_path,
            Some(json!({"expected_version": 0, "exposed": true})),
        )
        .await;
    assert_eq!(
        (status, refused["code"].clone()),
        (403, json!("auth.permission_denied"))
    );

    // The rules answer with stable codes.
    let (status, refused) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &account_path,
            Some(json!({"expected_version": 0, "writable": true})),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "validation.failed");
    assert_eq!(refused["errors"][0]["field"], "writable");
    assert_eq!(
        refused["errors"][0]["code"],
        "assistant_policy.requires_exposed"
    );
    let (status, refused) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &account_path,
            Some(json!({"expected_version": 0, "exposed": "yes"})),
        )
        .await;
    assert_eq!(
        (status, refused["code"].clone()),
        (400, json!("validation.failed"))
    );
    let (status, _) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &world.path("/objects/custom:missing/assistant-policy"),
            Some(json!({"expected_version": 0, "exposed": true})),
        )
        .await;
    assert_eq!(status, 404);

    // Turned on, versioned.
    let (status, switch) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &workspace_path,
            Some(json!({"expected_version": 0, "enabled": true})),
        )
        .await;
    assert_eq!(status, 200, "{switch}");
    assert_eq!(
        (switch["enabled"].clone(), switch["version"].clone()),
        (json!(true), json!(1))
    );
    let (status, stale) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &workspace_path,
            Some(json!({"expected_version": 0, "enabled": false})),
        )
        .await;
    assert_eq!(
        (status, stale["code"].clone()),
        (409, json!("records.version_conflict"))
    );
    let (status, account) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &account_path,
            Some(
                json!({"expected_version": 0, "exposed": true, "writable": true,
                        "indexable": true, "excluded_fields": ["custom:notes"]}),
            ),
        )
        .await;
    assert_eq!(status, 200, "{account}");
    assert_eq!(account["version"], 1);
    assert_eq!(account["excluded_fields"], json!(["custom:notes"]));
    assert_eq!(account["updated_by"]["id"], json!(admin));

    // It moved the metadata version, so the next sync takes it.
    let report = world.client.sync_once(context()).await.expect("sync");
    let definitions = report.definitions.expect("definitions refreshed");
    assert_eq!(
        definitions.assistant_policy,
        vec!["workspace", ACCOUNT],
        "{definitions:?}"
    );
    let (status, on_device) = world.call("GET", &account_path, None).await;
    assert_eq!(status, 200, "{on_device}");
    assert_eq!(on_device["writable"], true);
    assert_eq!(on_device["excluded_fields"], json!(["custom:notes"]));
    let (_, on_device) = world.call("GET", &workspace_path, None).await;
    assert_eq!(on_device["enabled"], true);
    // The device takes the policy; it never changes it.
    let (status, refused) = world
        .call(
            "PATCH",
            &account_path,
            Some(json!({"expected_version": 1, "exposed": false})),
        )
        .await;
    assert_eq!(
        (status, refused["code"].clone()),
        (403, json!("sync.server_only"))
    );
    // Nothing on the device, the web view included, can claim an
    // assistant's write.
    let marked = json!({"operations": [{
        "method": "create", "reference": "r0", "object": ACCOUNT,
        "values": {"name": "Claimed"}, "assistant": {"assistant": "siri"}
    }]});
    let (status, answer) = world
        .call("POST", &world.path("/composite"), Some(marked.clone()))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["results"][0]["status"], 400);
    assert_eq!(
        answer["results"][0]["body"]["errors"][0]["code"],
        "assistant.marker_not_accepted"
    );

    // A pushed assistant write is checked against the server's policy and
    // recorded as the assistant's.
    let device = [("x-test-device", Uuid::now_v7().to_string())];
    let composite = world.path("/composite");
    let (status, answer) = world
        .server_call(member, &device, "POST", &composite, Some(marked.clone()))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["results"][0]["status"], 201, "{answer}");
    let created = answer["results"][0]["body"]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let on_server = world
        .admin
        .get_record(ACCOUNT, &created, false)
        .await
        .expect("created");
    assert_eq!(on_server.name, "Claimed");
    // A request no device token authenticated cannot claim one.
    let (_, answer) = world
        .server_call(member, &[], "POST", &composite, Some(marked.clone()))
        .await;
    assert_eq!(answer["results"][0]["status"], 400, "{answer}");

    // Once the policy no longer allows it, the server refuses the push with
    // a stable code, which the device keeps like any refused write.
    let (status, _) = world
        .server_call(
            admin,
            &manage,
            "PATCH",
            &account_path,
            Some(json!({"expected_version": 1, "writable": false})),
        )
        .await;
    assert_eq!(status, 200);
    let (_, answer) = world
        .server_call(member, &device, "POST", &composite, Some(marked))
        .await;
    assert_eq!(answer["results"][0]["status"], 403, "{answer}");
    assert_eq!(
        answer["results"][0]["body"]["code"],
        "assistant.not_allowed"
    );
    // An unmarked write is not the policy's business.
    let (_, answer) = world
        .server_call(
            member,
            &device,
            "POST",
            &composite,
            Some(
                json!({"operations": [{"method": "create", "reference": "r0",
                "object": ACCOUNT, "values": {"name": "Typed"}}]}),
            ),
        )
        .await;
    assert_eq!(answer["results"][0]["status"], 201, "{answer}");
    world.finish().await;
}

#[tokio::test]
async fn the_replica_follows_the_servers_archive_state() {
    let world = World::new().await;
    let acme = world
        .admin
        .list_records(ACCOUNT, Default::default())
        .await
        .expect("server records")
        .records
        .into_iter()
        .find(|record| record.name == "Acme")
        .expect("acme");
    let records = world.path("/objects/custom:account/records");
    let one = format!("{records}/{}", acme.public_id);

    // Archiving is the server's: the bridge refuses it, as it refuses every
    // write the sync loop does not push.
    for action in ["archive", "unarchive"] {
        let (status, refused) = world
            .call(
                "POST",
                &format!("{one}/{action}?expected_version={}", acme.version),
                None,
            )
            .await;
        assert_eq!(status, 403, "{action}: {refused}");
        assert_eq!(refused["code"], "sync.server_only");
    }

    // The server archives it; the next pull brings the state down.
    let archived = world
        .admin
        .archive_record(ACCOUNT, &acme.public_id, acme.version, context())
        .await
        .expect("archive on the server");
    world.client.sync_once(context()).await.expect("sync");
    let (status, page) = world.call("GET", &records, None).await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["data"], json!([]), "default lists leave it out");
    let (status, page) = world
        .call("GET", &format!("{records}?status=archived"), None)
        .await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["data"][0]["name"], "Acme");
    assert!(page["data"][0]["archived_at"].is_string(), "{page}");
    let (status, read) = world.call("GET", &one, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["version"], json!(archived.version));
    assert!(read["archived_at"].is_string(), "{read}");

    // Unarchived on the server, it comes back on the device.
    world
        .admin
        .unarchive_record(ACCOUNT, &acme.public_id, archived.version, context())
        .await
        .expect("unarchive on the server");
    world.client.sync_once(context()).await.expect("sync");
    let (status, page) = world.call("GET", &records, None).await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["data"][0]["name"], "Acme");
    assert!(page["data"][0]["archived_at"].is_null(), "{page}");
    world.finish().await;
}

/// A synced workspace's server empties its bins, so a replica has no
/// removal date to show or set (ADR 0055 §5).
#[tokio::test]
async fn a_replica_has_no_removal_date() {
    let world = World::new().await;
    let one = json!({"object": ACCOUNT, "id": "never", "version": 1, "linked": 0});
    let shown = json!({"object": ACCOUNT, "id": "never", "version": 1});
    for (method, path, body, refused, code) in [
        ("GET", "/recycle-bin", None, 404, "resource.unavailable"),
        // Deleting for good needs the server, questions included (ADR 0056
        // §8).
        ("GET", "/recycle-bin/empty", None, 403, "sync.server_only"),
        (
            "POST",
            "/recycle-bin/empty",
            Some(json!({"cutoff": "2026-12-24T10:00:00Z", "count": 0})),
            403,
            "sync.server_only",
        ),
        (
            "POST",
            "/recycle-bin/delete",
            Some(json!({"records": [one]})),
            403,
            "sync.server_only",
        ),
        (
            "POST",
            "/recycle-bin/delete/preview",
            Some(json!({"records": [shown]})),
            403,
            "sync.server_only",
        ),
        (
            "POST",
            "/recycle-bin/told",
            Some(json!({"bins": []})),
            403,
            "sync.server_only",
        ),
    ] {
        let (status, answer) = world.call(method, &world.path(path), body).await;
        assert_eq!(status, refused, "{method} {path}: {answer}");
        assert_eq!(answer["code"], code);
    }
    world.finish().await;
}

/// A record deleted for good on the server leaves the phone at its next
/// sync, and the member is told that the restore they had waiting there
/// could not be done, without its name (ADR 0056 §5).
#[tokio::test]
async fn the_replica_tells_of_a_restore_overtaken_by_deleting_for_good() {
    let world = World::new().await;
    let bin = world.path("/recycle-bin/records");
    let notices = world.path("/drafts/notices");
    let mut gone = Vec::new();
    for name in ["Restored here", "Left in the bin"] {
        let (status, made) = world
            .call(
                "POST",
                &world.path("/objects/custom:account/records"),
                Some(json!({"name": name})),
            )
            .await;
        assert_eq!(status, 201, "{made}");
        gone.push(made["id"].as_str().expect("id").to_owned());
    }
    world.client.sync_once(context()).await.expect("push");
    for id in &gone {
        let record = world
            .admin
            .get_record(ACCOUNT, id, false)
            .await
            .expect("pushed");
        world
            .admin
            .delete_record(ACCOUNT, id, record.version, context())
            .await
            .expect("delete on the server");
    }
    world.client.sync_once(context()).await.expect("sync");
    let (_, page) = world.call("GET", &bin, None).await;
    assert_eq!(page["data"].as_array().map(Vec::len), Some(2), "{page}");

    // Offline, the member restores one of them.
    let row = page["data"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == json!(gone[0])))
        .expect("the row");
    let one = world.path(&format!("/objects/custom:account/records/{}", gone[0]));
    let (status, restored) = world
        .call(
            "POST",
            &format!("{one}/undelete?expected_version={}", row["version"]),
            None,
        )
        .await;
    assert_eq!(status, 200, "{restored}");

    // Meanwhile an administrator deletes both for good on the server.
    let admin = ObjectService::new(
        world.server_store.clone(),
        world.admin.caller().clone().in_person(),
    );
    let mut chosen = Vec::new();
    for id in &gone {
        let record = admin
            .get_record(ACCOUNT, id, true)
            .await
            .expect("in the bin");
        chosen.push(platform_objects::BinDeletion {
            record: platform_objects::BinChoice {
                object: ACCOUNT.into(),
                public_id: id.clone(),
                version: record.version,
            },
            linked: 0,
        });
    }
    let done = admin
        .delete_from_bin(&chosen, context())
        .await
        .expect("deleted for good");
    assert_eq!(done.deleted, 2, "{done:?}");

    let (_, before) = world.call("GET", &notices, None).await;
    assert_eq!(before["unrestored"], 0, "{before}");
    world.client.sync_once(context()).await.expect("sync");
    world.client.sync_once(context()).await.expect("and again");
    let (_, page) = world.call("GET", &bin, None).await;
    assert_eq!(page["data"], json!([]));
    let (status, _) = world.call("GET", &one, None).await;
    assert_eq!(status, 404);
    // Told once, of the one that was waiting; nothing is kept of either.
    let (status, told) = world.call("GET", &notices, None).await;
    assert_eq!(status, 200, "{told}");
    assert_eq!(
        told,
        json!({"expired": 0, "dropped": 0, "kept": 0, "returned": 0, "unrestored": 1})
    );
    let (status, left) = world
        .call("POST", &notices, Some(json!({"unrestored": 1})))
        .await;
    assert_eq!((status, &left["unrestored"]), (200, &json!(0)), "{left}");
    world.finish().await;
}

#[tokio::test]
async fn the_replica_forgets_records_the_server_purged() {
    let world = World::new().await;
    let acme = world
        .admin
        .list_records(ACCOUNT, Default::default())
        .await
        .expect("server records")
        .records
        .into_iter()
        .find(|record| record.name == "Acme")
        .expect("acme");
    let records = world.path("/objects/custom:account/records");
    let one = format!("{records}/{}", acme.public_id);

    // Deleted on the server: the device keeps it in its recycle bin, as
    // the server does.
    world
        .admin
        .delete_record(ACCOUNT, &acme.public_id, acme.version, context())
        .await
        .expect("delete on the server");
    world.client.sync_once(context()).await.expect("sync");
    let (status, bin) = world
        .call("GET", &format!("{records}?status=deleted"), None)
        .await;
    assert_eq!(status, 200, "{bin}");
    assert_eq!(bin["data"][0]["name"], "Acme", "{bin}");
    // The one bin answers on the phone as on the server, with who
    // deleted it.
    let deleter = world.admin.caller().user_id();
    let (status, bin) = world
        .call("GET", &world.path("/recycle-bin/records"), None)
        .await;
    assert_eq!(status, 200, "{bin}");
    let row = &bin["data"][0];
    assert_eq!(row["id"], json!(acme.public_id), "{bin}");
    assert_eq!(row["deleted_by"]["id"], json!(deleter), "{bin}");
    assert!(row["kept_until"].is_string(), "{bin}");
    assert_eq!(row["can_restore"], json!(true), "the member owns it");
    let (status, types) = world
        .call("GET", &world.path("/recycle-bin/types"), None)
        .await;
    assert_eq!(status, 200, "{types}");
    assert_eq!(types["data"][0]["object"], ACCOUNT, "{types}");
    assert_eq!(types["data"].as_array().map(Vec::len), Some(1));
    for query in ["type=custom:unknown", "type=custom:secret"] {
        let (status, answer) = world
            .call(
                "GET",
                &world.path(&format!("/recycle-bin/records?{query}")),
                None,
            )
            .await;
        assert_eq!(
            (status, &answer["code"]),
            (404, &json!("resource.unavailable"))
        );
    }
    for query in ["sort=size", "deleted_by=someone", "owner=me", "limit=many"] {
        let (status, answer) = world
            .call(
                "GET",
                &world.path(&format!("/recycle-bin/records?{query}")),
                None,
            )
            .await;
        assert_eq!(
            (status, &answer["code"]),
            (400, &json!("validation.failed"))
        );
    }

    // A sync before the purge keeps it there.
    let report = world.client.sync_once(context()).await.expect("sync");
    assert_eq!(report.revoked, 0);

    // The server purges its bin 15 days on; the next sync sees the purge
    // count move, asks which held records are gone, and forgets it.
    let outcome = purge_recycle_bin(
        world.server_store.clone(),
        world.workspace,
        chrono::Utc::now() + RECYCLE_BIN_RETENTION + chrono::TimeDelta::hours(1),
        std::time::Duration::from_secs(30),
    )
    .await
    .expect("purge");
    assert_eq!(outcome.purged, 1);
    let report = world.client.sync_once(context()).await.expect("sync");
    assert_eq!(report.revoked, 1, "{report:?}");
    let (status, bin) = world
        .call("GET", &format!("{records}?status=deleted"), None)
        .await;
    assert_eq!(status, 200, "{bin}");
    assert_eq!(bin["data"], json!([]), "{bin}");
    let (status, _) = world.call("GET", &one, None).await;
    assert_eq!(status, 404);
    // And it stays forgotten.
    let report = world.client.sync_once(context()).await.expect("sync");
    assert_eq!(report.revoked, 0);
    world.finish().await;
}

#[tokio::test]
async fn lookups_restored_on_the_server_reach_the_replica() {
    let world = World::new().await;
    let acme = world
        .admin
        .list_records(ACCOUNT, Default::default())
        .await
        .expect("server records")
        .records
        .into_iter()
        .find(|record| record.name == "Acme")
        .expect("acme");
    world
        .admin
        .create_object(
            CreateObject {
                name: "deal".into(),
                label: "Deal".into(),
                plural_label: "Deals".into(),
                description: None,
                name_label: None,
                sharing_model: Some(SharingModel::Private),
                grant_hierarchy: None,
                track_history: None,
                searchable: None,
                in_navigation: Some(true),
                notes_enabled: None,
            },
            context(),
        )
        .await
        .expect("deal object");
    world
        .admin
        .create_field(
            "custom:deal",
            CreateField {
                name: "account".into(),
                label: "Account".into(),
                field_type: FieldType::Lookup,
                description: None,
                required: false,
                unique: false,
                indexed: false,
                searchable: false,
                track_history: false,
                max_length: None,
                scale: None,
                options: Vec::new(),
                default_value: None,
                reference_object: Some(ACCOUNT.into()),
                reference_objects: None,
                delete_behaviour: None,
                hierarchy: false,
                shown_for: None,
                extensible: false,
                formula: None,
                formula_type: None,
                rollup: None,
                lookup_filter: None,
                read_permission: None,
                write_permission: None,
                governance: Default::default(),
                read_only: false,
                plugin_settings: None,
            },
            context(),
        )
        .await
        .expect("lookup");
    world
        .admin
        .set_object_permission(
            "custom:deal",
            world.role,
            AccessFlags {
                read: true,
                create: true,
                edit: true,
                delete: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant");
    let deal = ObjectService::new(
        world.server_store.clone(),
        ObjectCaller::new(
            world.workspace,
            world.member_id,
            BTreeSet::new(),
            vec![world.role],
        ),
    )
    .create_record(
        "custom:deal",
        json!({"name": "Big", "custom:account": acme.public_id})
            .as_object()
            .expect("values"),
        context(),
    )
    .await
    .expect("deal");
    world.client.sync_once(context()).await.expect("sync");
    let one = world.path(&format!("/objects/custom:deal/records/{}", deal.public_id));
    let (status, read) = world.call("GET", &one, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["custom:account"], json!(acme.public_id));

    // Deleting the account on the server clears the deal's lookup; the
    // device takes the clear.
    let deleted = world
        .admin
        .delete_record(ACCOUNT, &acme.public_id, acme.version, context())
        .await
        .expect("delete on the server");
    world.client.sync_once(context()).await.expect("sync");
    let (_, read) = world.call("GET", &one, None).await;
    assert!(read["custom:account"].is_null(), "{read}");

    // Undeleting it puts the lookup back, and the device takes that too.
    let (_, restore) = world
        .admin
        .undelete_record_with_lookups(ACCOUNT, &acme.public_id, deleted.version, context())
        .await
        .expect("undelete on the server");
    assert_eq!(restore.restored, 1);
    world.client.sync_once(context()).await.expect("sync");
    let (status, read) = world.call("GET", &one, None).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["custom:account"], json!(acme.public_id), "{read}");
    world.finish().await;
}

/// The ids of the apps the device's contributions offer, with their items'.
async fn offered_apps(world: &World) -> Vec<(String, Vec<String>)> {
    let (status, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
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
                    .filter_map(|item| item["id"].as_str().map(str::to_owned))
                    .collect(),
            )
        })
        .collect()
}

#[tokio::test]
async fn apps_reach_the_replica_filtered_for_the_member() {
    let world = World::new().await;
    let sales =
        plugin_contract::Manifest::parse_toml(include_str!("../../../plugins/sales/plugin.toml"))
            .expect("the Sales manifest");
    let installer = ObjectService::new(
        world.server_store.clone(),
        ObjectCaller::plugin_installer(world.workspace, Uuid::now_v7(), "platform.sales"),
    );
    installer
        .install_plugin_objects(&sales, context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects("platform.sales", context())
        .await
        .expect("resume");
    world.client.sync_once(context()).await.expect("sync");

    // The member reads neither leads nor opportunities: no Sales app, not
    // even its name.
    assert!(offered_apps(&world).await.is_empty());
    let (_, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert!(!ui.to_string().contains("platform.sales:sales"), "{ui}");

    // Leads only: the app, with leads and the reports page, and without
    // opportunities, their board or the report on them.
    world
        .admin
        .set_object_permission(
            "platform.sales:lead",
            world.role,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant");
    world.client.sync_once(context()).await.expect("sync");
    assert_eq!(
        offered_apps(&world).await,
        [(
            "platform.sales:sales".to_owned(),
            vec![
                "objects.platform.sales:lead".to_owned(),
                "reports".to_owned()
            ]
        )]
    );

    // Its Today cards (ADR 0041 §5): only the one over leads, answered by
    // the replica as on the server.
    let (_, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    let cards: Vec<&str> = ui["apps"][0]["cards"]
        .as_array()
        .expect("cards")
        .iter()
        .filter_map(|card| card["id"].as_str())
        .collect();
    assert_eq!(cards, ["platform.sales:new_leads_this_week"], "{ui}");
    assert_eq!(ui["apps"][0]["cards"][0]["presentation"], "count", "{ui}");
    assert_eq!(
        ui["apps"][0]["cards"][0]["route"], "/o/platform.sales:lead",
        "{ui}"
    );
    let (status, card) = world
        .call(
            "GET",
            &world.path("/dashboard-cards/platform.sales:new_leads_this_week"),
            None,
        )
        .await;
    assert_eq!(status, 200, "{card}");
    assert_eq!(card["presentation"], "count", "{card}");
    assert_eq!(card["count"], 0, "{card}");
    // Its comparison period is answered on the device too, as the member.
    assert_eq!(
        card["compare"],
        json!({"label": "last week", "count": 0}),
        "{card}"
    );
    // Cards over opportunities, which the member cannot read, and cards
    // that do not exist, are missing alike.
    for missing in [
        "platform.sales:my_open_opportunities",
        "platform.sales:open_pipeline",
        "platform.sales:nothing",
        "nothing",
    ] {
        let (status, problem) = world
            .call(
                "GET",
                &world.path(&format!("/dashboard-cards/{missing}")),
                None,
            )
            .await;
        assert_eq!(status, 404, "{missing}: {problem}");
        assert_eq!(problem["code"], "resource.unavailable", "{problem}");
    }
    world.finish().await;
}

/// Add to Contacts on a synced device (ADR 0052 §4): the shell records a
/// save through the bridge, the replica keeps it, and the next sync has the
/// server audit it once.
#[tokio::test]
async fn a_save_to_contacts_goes_through_the_bridge_and_the_next_sync() {
    let world = World::new().await;
    let settings_admin = ObjectService::new(
        world.server_store.clone(),
        ObjectCaller::new(
            world.workspace,
            Uuid::now_v7(),
            BTreeSet::from([CONTACTS_EXPORT_MANAGE_PERMISSION.to_owned()]),
            Vec::new(),
        ),
    );
    let version = settings_admin
        .workspace_settings()
        .await
        .expect("settings")
        .version;
    settings_admin
        .update_workspace_settings(
            UpdateWorkspaceSettings {
                contacts_export_ios: Some(Some(json!(true))),
                expected_version: version,
                ..UpdateWorkspaceSettings::default()
            },
            context(),
        )
        .await
        .expect("allowed");
    let (status, made) = world
        .call(
            "POST",
            &world.path(&format!("/objects/{ACCOUNT}/records")),
            Some(json!({"name": "Acme Lda"})),
        )
        .await;
    assert_eq!(status, 201, "{made}");
    let id = made["id"].as_str().expect("id").to_owned();
    let (status, body) = world
        .call(
            "POST",
            &world.path(&format!(
                "/objects/{ACCOUNT}/records/{id}/device-contacts-exports"
            )),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 204, "{body}");
    world.client.sync_once(context()).await.expect("sync");
    let pool = world.files[0].pool(world.workspace).await.expect("pool");
    let audited: Vec<(String,)> = sqlx::query_as(
        "SELECT target FROM audit_log WHERE action = 'records.record.exported_to_device_contacts'",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    assert_eq!(audited, [(format!("record:{id}"),)]);
    world.finish().await;
}

fn form_draft(key: &str, revision: i64, text: &str) -> Value {
    json!({
        "key": key,
        "kind": "edit",
        "object": ACCOUNT,
        "document": {"format": 1, "fields": {"custom:notes": {"start": "", "value": text, "type": "text"}}},
        "expected_revision": revision,
        "writer": "tab-1",
    })
}

#[tokio::test]
async fn drafts_are_kept_on_the_device_for_the_member_and_never_pushed() {
    let world = World::new().await;
    let (status, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(status, 200, "{ui}");
    assert_eq!(
        ui["drafts"],
        json!({"store": "host", "expiry_days": 7, "max_drafts": 50, "max_bytes": 1_048_576})
    );
    let id = Uuid::now_v7();
    let one = world.path(&format!("/drafts/{id}"));
    let (status, saved) = world
        .call(
            "PUT",
            &one,
            Some(form_draft(
                "[\"edit\",\"custom:account\",\"r1\"]",
                0,
                "Gate code",
            )),
        )
        .await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["revision"], 1);
    // A stale revision is another tab's newer write.
    let (status, stale) = world
        .call(
            "PUT",
            &one,
            Some(form_draft(
                "[\"edit\",\"custom:account\",\"r1\"]",
                0,
                "Older",
            )),
        )
        .await;
    assert_eq!(
        (status, stale["code"].as_str()),
        (409, Some("drafts.revision_conflict"))
    );
    let (status, saved) = world
        .call(
            "PUT",
            &one,
            Some(form_draft(
                "[\"edit\",\"custom:account\",\"r1\"]",
                1,
                "Gate code 4411",
            )),
        )
        .await;
    assert_eq!((status, saved["revision"].as_i64()), (200, Some(2)));
    let (status, listed) = world.call("GET", &world.path("/drafts"), None).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["data"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        listed["data"][0]["document"]["fields"]["custom:notes"]["value"],
        "Gate code 4411"
    );
    // A form never writes the replica's own kind, nor a draft too large.
    let mut kept = form_draft("k2", 0, "x");
    kept["kind"] = json!("kept");
    let (status, refused) = world
        .call(
            "PUT",
            &world.path(&format!("/drafts/{}", Uuid::now_v7())),
            Some(kept),
        )
        .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (422, Some("drafts.invalid"))
    );
    let large = form_draft("k3", 0, &"x".repeat(1_048_577));
    let (status, refused) = world
        .call(
            "PUT",
            &world.path(&format!("/drafts/{}", Uuid::now_v7())),
            Some(large),
        )
        .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (413, Some("drafts.too_large"))
    );
    // No change log entry, so nothing pushes.
    assert!(world
        .client
        .engine()
        .push_queue()
        .await
        .expect("queue")
        .is_empty());
    let (status, _) = world.call("DELETE", &one, None).await;
    assert_eq!(status, 204);
    let (status, gone) = world.call("GET", &one, None).await;
    assert_eq!(
        (status, gone["code"].as_str()),
        (404, Some("drafts.not_found"))
    );
    world.finish().await;
}

#[tokio::test]
async fn draft_routes_are_scoped_to_the_workspace_and_the_member() {
    let world = World::new().await;
    let id = Uuid::now_v7();
    let one = world.path(&format!("/drafts/{id}"));
    let (status, _) = world
        .call("PUT", &one, Some(form_draft("k", 0, "Ada's notes")))
        .await;
    assert_eq!(status, 200);
    // Another workspace is concealed, as the server conceals it.
    let elsewhere = format!("/api/v1/workspaces/{}/drafts", Uuid::now_v7());
    let (status, hidden) = world.call("GET", &elsewhere, None).await;
    assert_eq!(
        (status, hidden["code"].as_str()),
        (404, Some("workspace.not_found"))
    );
    // Another member on the same device file sees none of Ada's drafts,
    // cannot read, overwrite or discard them, and keeps their own apart.
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(world.device_files.clone()));
    let colleague = Bridge::new(DeviceHost::new(
        ObjectService::new(
            store,
            ObjectCaller::new(
                world.workspace,
                world.colleague,
                BTreeSet::new(),
                vec![world.role],
            ),
        )
        .with_replica()
        .with_client_ids(),
        Member {
            display_name: "Grace Hopper".into(),
            email: None,
            permissions: BTreeSet::new(),
            roles: BTreeSet::new(),
        },
        Workspace {
            name: "Analytical Engines".into(),
        },
    ));
    let call = |method: &str, path: &str, body: Option<Value>| {
        let mut request = http::Request::builder().method(method).uri(path);
        if body.is_some() {
            request = request.header("content-type", "application/json");
        }
        let bytes = body
            .map(|body| serde_json::to_vec(&body).expect("body"))
            .unwrap_or_default();
        let request = request.body(bytes).expect("request");
        let colleague = colleague.clone();
        async move {
            let response = colleague.handle(request).await;
            let value: Value = if response.body().is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(response.body()).expect("JSON")
            };
            (response.status().as_u16(), value)
        }
    };
    let (status, listed) = call("GET", &world.path("/drafts"), None).await;
    assert_eq!(
        (status, listed["data"].as_array().map(Vec::len)),
        (200, Some(0))
    );
    let (status, _) = call("GET", &one, None).await;
    assert_eq!(status, 404);
    let (status, _) = call("DELETE", &one, None).await;
    assert_eq!(status, 204, "nothing of theirs to discard");
    let (status, _) = call("DELETE", &world.path("/drafts"), None).await;
    assert_eq!(status, 204);
    let (status, theirs) = call("PUT", &one, Some(form_draft("k", 0, "Grace's notes"))).await;
    assert_eq!((status, theirs["revision"].as_i64()), (200, Some(1)));
    let (status, mine) = world.call("GET", &one, None).await;
    assert_eq!(status, 200);
    assert_eq!(
        mine["document"]["fields"]["custom:notes"]["value"],
        "Ada's notes"
    );
    assert_eq!(mine["revision"], 1);
    world.finish().await;
}

#[tokio::test]
async fn an_expired_lease_locks_drafts_and_a_sync_brings_them_back() {
    let world = World::new().await;
    let one = world.path(&format!("/drafts/{}", Uuid::now_v7()));
    let (status, _) = world
        .call("PUT", &one, Some(form_draft("k", 0, "Kept")))
        .await;
    assert_eq!(status, 200);
    world
        .client
        .engine()
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    for (method, path, body) in [
        ("GET", world.path("/drafts"), None),
        ("GET", one.clone(), None),
        ("DELETE", one.clone(), None),
        // The sweep too: while locked, the device's clock is not trusted.
        ("POST", world.path("/drafts/sweep"), None),
        ("GET", world.path("/drafts/notices"), None),
        (
            "POST",
            world.path("/drafts/notices"),
            Some(json!({"expired": 1, "kept": 1})),
        ),
    ] {
        let (status, locked) = world.call(method, &path, body).await;
        assert_eq!(
            (status, locked["code"].as_str()),
            (409, Some("sync.lease_expired")),
            "{method} {path}"
        );
        assert!(
            locked["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("reach the server")),
            "{locked}"
        );
    }
    world.client.sync_once(context()).await.expect("sync");
    let (status, draft) = world.call("GET", &one, None).await;
    assert_eq!(
        status, 200,
        "unavailable while locked, not deleted: {draft}"
    );
    world.finish().await;
}

#[tokio::test]
async fn a_draft_body_past_the_limit_is_too_large() {
    let world = World::new().await;
    let one = world.path(&format!("/drafts/{}", Uuid::now_v7()));
    // Past the route's limit, and past axum's default too.
    let text = "x".repeat(2_500_000);
    let (status, refused) = world
        .call("PUT", &one, Some(form_draft("k", 0, &text)))
        .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (413, Some("drafts.too_large")),
        "{}",
        refused["detail"]
    );
    // Just past the document's limit: the same answer, from the engine.
    let text = "x".repeat(1_048_600);
    let (status, refused) = world
        .call("PUT", &one, Some(form_draft("k", 0, &text)))
        .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (413, Some("drafts.too_large"))
    );
    world.finish().await;
}

#[tokio::test]
async fn notices_are_read_then_acknowledged() {
    let world = World::new().await;
    world
        .client
        .engine()
        .sweep_local_drafts()
        .await
        .expect("sweep");
    let (status, notices) = world
        .call("GET", &world.path("/drafts/notices"), None)
        .await;
    assert_eq!(status, 200, "{notices}");
    assert_eq!(
        notices,
        json!({"expired": 0, "dropped": 0, "kept": 0, "returned": 0, "unrestored": 0})
    );
    let (status, refused) = world
        .call(
            "POST",
            &world.path("/drafts/notices"),
            Some(json!({"expired": -1})),
        )
        .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (422, Some("drafts.invalid"))
    );
    let (status, left) = world
        .call(
            "POST",
            &world.path("/drafts/notices"),
            Some(json!({"expired": 1, "kept": 0, "dropped": 0})),
        )
        .await;
    assert_eq!(status, 200, "{left}");
    assert_eq!(left["expired"], 0);
    world.finish().await;
}

#[tokio::test]
async fn a_wipe_deletes_the_members_drafts_with_the_file() {
    let world = World::new().await;
    let one = world.path(&format!("/drafts/{}", Uuid::now_v7()));
    let (status, _) = world
        .call("PUT", &one, Some(form_draft("k", 0, "Gate code 4411")))
        .await;
    assert_eq!(status, 200);
    let file = world.device_files.path_for(world.workspace);
    let bytes = std::fs::read(&file).expect("file");
    assert!(
        !bytes
            .windows(b"Gate code 4411".len())
            .any(|window| window == b"Gate code 4411"),
        "drafts are encrypted with the workspace"
    );
    world
        .device_files
        .wipe(world.workspace)
        .await
        .expect("wipe");
    assert!(!file.exists(), "the file goes, drafts with it");
    // Made again, the workspace is a new, empty file under a new key.
    let made = world.device_files.create(world.workspace).await;
    made.expect("made again");
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(world.device_files.clone()));
    let reopened = ObjectService::new(
        store,
        ObjectCaller::new(
            world.workspace,
            world.member_id,
            BTreeSet::new(),
            vec![world.role],
        ),
    )
    .with_replica();
    assert!(reopened.local_drafts().await.expect("drafts").is_empty());
    world.finish().await;
}

/// A small plugin whose visits prepare a text to their client.
fn visits_plugin() -> plugin_contract::Manifest {
    plugin_contract::Manifest::parse_toml(
        r#"
manifest_version = 1
id = "example.visits"
name = "Visits"
version = "0.1.0"
description = "Visits"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[storage]
backends = ["postgres", "sqlite"]

[capabilities]
database = false
audit = false
event_publish = []
event_consume = []
outbound_http = []
secrets = []
object_storage = false

[[objects]]
name = "client"
label = "Client"
plural_label = "Clients"
key_prefix = "vcl"
sharing_model = "private"

[[objects.fields]]
name = "mobile"
label = "Mobile"
field_type = "phone"

[[objects]]
name = "visit"
label = "Visit"
plural_label = "Visits"
key_prefix = "vis"
sharing_model = "read"

[[objects.fields]]
name = "client"
label = "Client"
field_type = "lookup"
reference_object = "example.visits:client"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
required = true
options = [
  { value = "planned", label = "Planned", default = true },
  { value = "leaving", label = "Leaving" },
]

[[objects.quick_actions]]
name = "leave"
label = "Leave"
presets = { status = "leaving" }

[objects.quick_actions.message]
to = ["client.mobile"]

[objects.quick_actions.message.template]
en = "Hi[[ {{record.client.name|first_word}}]], on my way[[, {{member.first_name}}]][[ from {{workspace.name}}]]."
"#,
    )
    .expect("the manifest parses")
}

/// On my way on a synced phone (ADR 0041 §9): the text is prepared on the
/// device, from the records it holds, with nothing asked of the server. A
/// client the device does not hold is told apart from a client with no
/// number. The text itself is the server's to change, and there only who
/// manages objects may: whoever may only customise the object is refused,
/// on update and on reset. Another workspace's route knows nothing of it.
#[tokio::test]
async fn a_synced_device_prepares_the_message_itself() {
    const CLIENT: &str = "example.visits:client";
    const VISIT: &str = "example.visits:visit";
    let world = World::new().await;
    let office = Uuid::now_v7();
    let installer = ObjectService::new(
        world.server_store.clone(),
        ObjectCaller::plugin_installer(world.workspace, office, "example.visits"),
    );
    installer
        .install_plugin_objects(&visits_plugin(), context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects("example.visits", context())
        .await
        .expect("resume");
    for object in [CLIENT, VISIT] {
        world
            .admin
            .set_object_permission(
                object,
                world.role,
                AccessFlags {
                    read: true,
                    create: true,
                    edit: true,
                    customise: true,
                    ..AccessFlags::default()
                },
                context(),
            )
            .await
            .expect("access");
    }
    let values = |value: Value| value.as_object().cloned().expect("an object");
    let member = ObjectService::new(
        world.server_store.clone(),
        ObjectCaller::new(
            world.workspace,
            world.member_id,
            BTreeSet::new(),
            vec![world.role],
        ),
    );
    // The member's own client reaches the device; the office's does not,
    // since clients are private.
    let mine = member
        .create_record(
            CLIENT,
            &values(json!({"name": "Maria Silva", "example.visits:mobile": "+351 912 345 678"})),
            context(),
        )
        .await
        .expect("my client");
    let quiet = member
        .create_record(CLIENT, &values(json!({"name": "Rui"})), context())
        .await
        .expect("a client with no number");
    let theirs = world
        .admin
        .create_record(
            CLIENT,
            &values(json!({"name": "Hidden", "example.visits:mobile": "+351 913 000 000"})),
            context(),
        )
        .await
        .expect("their client");
    let mut visits = Vec::new();
    for client in [&mine, &quiet, &theirs] {
        let visit = world
            .admin
            .create_record(
                VISIT,
                &values(json!({"name": "Leak", "example.visits:client": client.public_id})),
                context(),
            )
            .await
            .expect("visit");
        visits.push(visit.public_id);
    }
    world.client.sync_once(context()).await.expect("sync");

    let message = |visit: &str| {
        world.path(&format!(
            "/objects/{VISIT}/records/{visit}/quick-actions/leave/message"
        ))
    };
    // Prepared here: the server never sees the request. Its routes are
    // not reachable from a GET through the bridge, and the answer names
    // the workspace as the device holds it.
    let (status, ready) = world.call("GET", &message(&visits[0]), None).await;
    assert_eq!(status, 200, "{ready}");
    assert_eq!(ready["status"], "ready", "{ready}");
    assert_eq!(ready["to"], "+351912345678");
    let text = ready["body"].as_str().expect("a text");
    assert!(text.starts_with("Hi Maria, on my way"), "{text}");
    assert!(!text.contains("{{") && !text.contains("[["), "{text}");
    // A client's number and a text for them are never kept by a cache.
    let direct = world
        .bridge
        .handle(
            http::Request::builder()
                .method("GET")
                .uri(message(&visits[0]))
                .body(Vec::new())
                .expect("request"),
        )
        .await;
    assert_eq!(
        direct
            .headers()
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("private, no-store")
    );
    // A client with no number, and a client this device does not hold,
    // are told apart; neither says anything of the client.
    let (status, none) = world.call("GET", &message(&visits[1]), None).await;
    assert_eq!(status, 200, "{none}");
    assert_eq!(none, json!({"status": "no_number"}));
    let (status, absent) = world.call("GET", &message(&visits[2]), None).await;
    assert_eq!(status, 200, "{absent}");
    assert_eq!(absent, json!({"status": "not_here"}));
    // The server, which holds every record, says only that there is no
    // number the member may use, and marks the answer as not to be kept.
    let (status, on_server) = world
        .server_call(world.member_id, &[], "GET", &message(&visits[2]), None)
        .await;
    assert_eq!(status, 200, "{on_server}");
    assert_eq!(on_server, json!({"status": "no_number"}));

    // Another workspace has no such visit, whoever asks.
    let elsewhere = format!(
        "/api/v1/workspaces/{}/objects/{VISIT}/records/{}/quick-actions/leave/message",
        Uuid::now_v7(),
        visits[0]
    );
    let manage = [("x-test-permissions", OBJECTS_MANAGE_PERMISSION.to_owned())];
    let (status, other) = world
        .server_call(world.member_id, &manage, "GET", &elsewhere, None)
        .await;
    assert_eq!(status, 404, "{other}");
    // Not three digits alone: a time or an id can hold those by chance.
    for part in ["+351", "912 345", "912345"] {
        assert!(!other.to_string().contains(part), "{other}");
    }

    // The editor on the device reads the text and cannot change it: the
    // text is the server's.
    let templates = world.path(&format!("/objects/{VISIT}/action-messages"));
    let (status, listed) = world.call("GET", &templates, None).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["data"][0]["can_edit"], false, "{listed}");
    let version = listed["data"][0]["action"]["version"].clone();
    let put = format!("{templates}/leave");
    let (status, refused) = world
        .call(
            "PUT",
            &put,
            Some(json!({"expected_version": version, "body": "Coming"})),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "sync.server_only");

    // On the server, whoever may customise visits but does not manage
    // objects reads the text and is refused its change and its reset.
    let (status, seen) = world
        .server_call(world.member_id, &[], "GET", &templates, None)
        .await;
    assert_eq!(status, 200, "{seen}");
    assert_eq!(seen["data"][0]["can_edit"], false, "{seen}");
    for body in [json!("Coming"), Value::Null] {
        let (status, denied) = world
            .server_call(
                world.member_id,
                &[],
                "PUT",
                &put,
                Some(json!({"expected_version": version, "body": body})),
            )
            .await;
        assert_eq!(status, 403, "{denied}");
        assert_eq!(denied["code"], "auth.permission_denied", "{denied}");
    }
    // Who manages objects may, and resets it too.
    let (status, managed) = world
        .server_call(world.member_id, &manage, "GET", &templates, None)
        .await;
    assert_eq!(status, 200, "{managed}");
    assert_eq!(managed["data"][0]["can_edit"], true, "{managed}");
    let (status, saved) = world
        .server_call(
            world.member_id,
            &manage,
            "PUT",
            &put,
            Some(json!({"expected_version": version, "body": "Coming"})),
        )
        .await;
    assert_eq!(status, 200, "{saved}");
    let (status, reset) = world
        .server_call(
            world.member_id,
            &manage,
            "PUT",
            &put,
            Some(json!({"expected_version": saved["action"]["version"], "body": null})),
        )
        .await;
    assert_eq!(status, 200, "{reset}");
    assert_eq!(reset["action"]["message"]["body"], Value::Null);
    world.finish().await;
}
