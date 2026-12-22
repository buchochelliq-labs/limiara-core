//! Reviewing sync conflicts on the device (ADR 0036 slice 2, ADR 0041 §8),
//! end to end over the SQLite replica. The server is the workspace API's
//! object routes over a SQLite workspace on a local port; the device syncs
//! with the real HTTP transport, and the member's edits, the conflict list
//! and each settle go through `Bridge::handle`, as the web shell sends them.
//! The office's changes are made on the server by an administrator.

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

const VISIT: &str = "custom:visit";
const STATUS: &str = "custom:status";
const NOTE: &str = "custom:note";
const CODE: &str = "custom:code";
const CODE_READ: &str = "visits.code.read";

fn context() -> MutationContext {
    MutationContext::new(Uuid::now_v7())
}

fn values(value: Value) -> serde_json::Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => serde_json::Map::new(),
    }
}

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
    request.extensions_mut().insert(Caller {
        tenant_id,
        user_id,
        permissions: BTreeSet::new(),
        source: MutationSource::device(None),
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
    files: [Arc<SqliteTenantDatabases>; 2],
    workspace: Uuid,
    member_id: Uuid,
    office_id: Uuid,
    admin: ObjectService,
    client: SyncClient<HttpTransport>,
    bridge: Bridge,
}

fn text_field(name: &str) -> CreateField {
    serde_json::from_value(json!({"name": name, "label": name, "field_type": "text"}))
        .expect("field")
}

impl World {
    async fn new() -> Self {
        let server_directory = tempfile::tempdir().expect("server dir");
        let server_files = Arc::new(SqliteTenantDatabases::new(
            server_directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(server_files.clone()));
        let workspace = Uuid::now_v7();
        let office_id = Uuid::now_v7();
        let admin = ObjectService::new(
            store.clone(),
            ObjectCaller::new(
                workspace,
                office_id,
                [
                    OBJECTS_MANAGE_PERMISSION,
                    RECORDS_MODIFY_ALL_PERMISSION,
                    CODE_READ,
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
                Vec::new(),
            ),
        );
        admin
            .create_object(
                CreateObject {
                    name: "visit".into(),
                    label: "Visit".into(),
                    plural_label: "Visits".into(),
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
        let status: CreateField = serde_json::from_value(json!({
            "name": "status", "label": "Status", "field_type": "picklist",
            "options": [
                {"value": "scheduled", "label": "Scheduled"},
                {"value": "in_progress", "label": "In progress"},
                {"value": "cancelled", "label": "Cancelled"},
            ],
        }))
        .expect("status field");
        admin
            .create_field(VISIT, status, context())
            .await
            .expect("status");
        admin
            .create_field(VISIT, text_field("note"), context())
            .await
            .expect("note");
        admin
            .create_field(VISIT, text_field("code"), context())
            .await
            .expect("code");
        let role = Uuid::now_v7();
        admin
            .set_object_permission(
                VISIT,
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
        let server = Server {
            store: store.clone(),
            roles: Arc::new(BTreeMap::from([(member_id, vec![role])])),
        };
        let users = json!({"data": [
            {"id": member_id, "name": "Rita Sousa", "manager_id": null},
            {"id": office_id, "name": "Office Desk", "manager_id": null},
        ], "can_manage": false});
        let roles = json!({"data": [{"id": role, "name": "Technicians"}]});
        let app = platform_objects_http::routes::<Server>()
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
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move { axum::serve(listener, app).await });

        let device_directory = tempfile::tempdir().expect("device dir");
        let device_files = platform_device::device_databases(
            device_directory.path(),
            Arc::new(platform_device::MemoryKeys::new()),
        );
        let engine = ObjectService::new(
            Arc::new(SqliteObjectStore::new(device_files.clone())),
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
        engine
            .set_offline_limit(3_600)
            .await
            .expect("offline limit");
        client.sync_once(context()).await.expect("first sync");
        let bridge = Bridge::new(DeviceHost::new(
            engine,
            Member {
                display_name: "Rita Sousa".into(),
                email: None,
                permissions: BTreeSet::new(),
                roles: BTreeSet::from(["Technicians".to_owned()]),
            },
            Workspace {
                name: "Field team".into(),
            },
        ));
        Self {
            _directories: (server_directory, device_directory),
            files: [server_files, device_files],
            workspace,
            member_id,
            office_id,
            admin,
            client,
            bridge,
        }
    }

    async fn finish(self) {
        for files in &self.files {
            files.close_all().await;
        }
    }

    async fn sync(&self) {
        self.client.sync_once(context()).await.expect("sync");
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

    async fn conflicts(&self) -> Value {
        let (status, body) = self.call("GET", &self.path("/sync/conflicts"), None).await;
        assert_eq!(status, 200, "{body}");
        body
    }

    async fn settle(&self, id: &str, choice: Value) -> (u16, Value) {
        self.call(
            "POST",
            &self.path(&format!("/sync/conflicts/custom:visit/{id}/settle")),
            Some(choice),
        )
        .await
    }

    /// A visit the member owns, made on the server and taken by the device.
    async fn visit(&self) -> Record {
        let made = self
            .admin
            .create_record(
                VISIT,
                &values(json!({
                    "name": "Boiler service, Rua das Flores 12",
                    STATUS: "scheduled",
                    NOTE: "Ring twice",
                    CODE: "1234",
                })),
                context(),
            )
            .await
            .expect("visit");
        let made = self
            .admin
            .change_owner(
                VISIT,
                &made.public_id,
                self.member_id,
                made.version,
                context(),
            )
            .await
            .expect("owned by the member");
        self.sync().await;
        made
    }

    /// The member's edit on the device, offline: they started the visit
    /// and left a note.
    async fn edit_on_device(&self, id: &str, change: Value) {
        let (_, record) = self
            .call(
                "GET",
                &self.path(&format!("/objects/custom:visit/records/{id}")),
                None,
            )
            .await;
        let mut body = values(change);
        body.insert("expected_version".into(), record["version"].clone());
        let (status, answer) = self
            .call(
                "PATCH",
                &self.path(&format!("/objects/custom:visit/records/{id}")),
                Some(Value::Object(body)),
            )
            .await;
        assert_eq!(status, 200, "{answer}");
    }

    /// The office's change on the server.
    async fn edit_at_office(&self, id: &str, change: Value) -> Record {
        let current = self.on_server(id).await;
        self.admin
            .update_record(VISIT, id, current.version, &values(change), context())
            .await
            .expect("office edit")
    }

    async fn on_server(&self, id: &str) -> Record {
        self.admin
            .get_record(VISIT, id, true)
            .await
            .expect("server copy")
    }

    /// The record updates the server audited as the member's.
    async fn member_updates_audited(&self, id: &str) -> i64 {
        let pool = self.files[0].pool(self.workspace).await.expect("pool");
        sqlx::query_scalar(
            "SELECT count(*) FROM audit_log WHERE action = 'records.record.updated' \
             AND actor_id = ?1 AND target = ?2",
        )
        .bind(self.member_id.to_string())
        .bind(format!("record:{id}"))
        .fetch_one(&pool)
        .await
        .expect("audit")
    }

    /// The cancelled visit: the office cancelled it while the member, offline,
    /// set it in progress with a note.
    async fn cancelled_visit(&self) -> Record {
        let visit = self.visit().await;
        self.edit_on_device(
            &visit.public_id,
            json!({STATUS: "in_progress", NOTE: "Gate code changed, parked at the back"}),
        )
        .await;
        self.edit_at_office(
            &visit.public_id,
            json!({STATUS: "cancelled", NOTE: "Customer cancelled by phone"}),
        )
        .await;
        self.sync().await;
        visit
    }
}

fn field<'a>(entry: &'a Value, name: &str) -> &'a Value {
    entry["fields"]
        .as_array()
        .and_then(|fields| fields.iter().find(|field| field["field"] == name))
        .unwrap_or(&Value::Null)
}

#[tokio::test]
async fn a_conflicted_push_waits_for_the_member_field_by_field() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    let body = world.conflicts().await;
    let data = body["data"].as_array().expect("data");
    assert_eq!(data.len(), 1, "{body}");
    let entry = &data[0];
    assert_eq!(entry["object"], VISIT);
    assert_eq!(entry["record_id"], visit.public_id.as_str());
    assert_eq!(entry["available"], true);
    assert_eq!(entry["object_label"], "Visit");
    assert_eq!(entry["name"], "Boiler service, Rua das Flores 12");
    assert_eq!(entry["office"]["updated_by"], json!(world.office_id));
    assert_eq!(entry["deletion"], Value::Null);
    let status = field(entry, STATUS);
    assert_eq!(status["label"], "Status");
    assert_eq!(status["type"], "picklist");
    assert_eq!(status["editable"], true);
    assert_eq!(status["start"], "scheduled");
    assert_eq!(status["office"], "cancelled");
    assert_eq!(status["mine"], "in_progress");
    let note = field(entry, NOTE);
    assert_eq!(note["start"], "Ring twice");
    assert_eq!(note["office"], "Customer cancelled by phone");
    assert_eq!(note["mine"], "Gate code changed, parked at the back");
    // A field only one side changed is not a conflict.
    assert_eq!(field(entry, CODE), &Value::Null);
    assert_eq!(entry["fields"].as_array().map(Vec::len), Some(2));
    // Who saved the office's copy, from the offline directory.
    assert_eq!(body["names"][world.office_id.to_string()], "Office Desk");
    // Nothing reached the server while it waits.
    assert_eq!(world.member_updates_audited(&visit.public_id).await, 0);
    // Syncing again keeps it waiting, once.
    world.sync().await;
    assert_eq!(
        world.conflicts().await["data"].as_array().map(Vec::len),
        Some(1)
    );
    world.finish().await;
}

#[tokio::test]
async fn keeping_mine_pushes_the_members_values_and_is_audited() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    assert_eq!(settled["deleted"], false);
    assert_eq!(world.conflicts().await["data"], json!([]));
    world.sync().await;
    let server = world.on_server(&visit.public_id).await;
    assert_eq!(server.values[STATUS], json!("in_progress"));
    assert_eq!(
        server.values[NOTE],
        json!("Gate code changed, parked at the back")
    );
    assert_eq!(world.member_updates_audited(&visit.public_id).await, 1);
    assert_eq!(world.conflicts().await["data"], json!([]));
    world.finish().await;
}

#[tokio::test]
async fn taking_the_offices_pushes_nothing() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "office"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    world.sync().await;
    let server = world.on_server(&visit.public_id).await;
    assert_eq!(server.values[STATUS], json!("cancelled"));
    assert_eq!(server.values[NOTE], json!("Customer cancelled by phone"));
    assert_eq!(world.member_updates_audited(&visit.public_id).await, 0);
    // The device now shows the office's copy.
    let (_, local) = world
        .call(
            "GET",
            &world.path(&format!(
                "/objects/custom:visit/records/{}",
                visit.public_id
            )),
            None,
        )
        .await;
    assert_eq!(local[STATUS], "cancelled", "{local}");
    assert_eq!(world.conflicts().await["data"], json!([]));
    world.finish().await;
}

#[tokio::test]
async fn choosing_per_field_pushes_only_the_kept_fields() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    // Every conflicting field needs a side, and only those.
    for refused in [
        json!({"choice": "fields", "fields": {STATUS: "office"}}),
        json!({"choice": "fields", "fields": {STATUS: "office", NOTE: "mine", CODE: "mine"}}),
        json!({"choice": "fields", "fields": {STATUS: "theirs", NOTE: "mine"}}),
        json!({"choice": "everything"}),
        json!({"choice": "mine", "fields": {STATUS: "office"}}),
    ] {
        let (status, body) = world.settle(&visit.public_id, refused.clone()).await;
        assert_eq!(status, 400, "{refused}: {body}");
        assert_eq!(body["code"], "sync.choice_invalid", "{refused}: {body}");
    }
    assert_eq!(
        world.conflicts().await["data"].as_array().map(Vec::len),
        Some(1)
    );
    let (status, settled) = world
        .settle(
            &visit.public_id,
            json!({"choice": "fields", "fields": {STATUS: "office", NOTE: "mine"}}),
        )
        .await;
    assert_eq!(status, 200, "{settled}");
    world.sync().await;
    let server = world.on_server(&visit.public_id).await;
    assert_eq!(server.values[STATUS], json!("cancelled"));
    assert_eq!(
        server.values[NOTE],
        json!("Gate code changed, parked at the back")
    );
    assert_eq!(world.member_updates_audited(&visit.public_id).await, 1);
    world.finish().await;
}

#[tokio::test]
async fn unreadable_fields_are_never_returned_and_keep_the_offices_value() {
    let world = World::new().await;
    let visit = world.visit().await;
    world
        .edit_on_device(
            &visit.public_id,
            json!({STATUS: "in_progress", CODE: "my-secret-9911"}),
        )
        .await;
    world
        .edit_at_office(
            &visit.public_id,
            json!({STATUS: "cancelled", CODE: "office-secret-5522"}),
        )
        .await;
    // The office then restricts the field: the member may no longer read it.
    let code = world
        .admin
        .describe(VISIT)
        .await
        .expect("describe")
        .0
        .fields
        .into_iter()
        .find(|field| field.api_name == CODE)
        .expect("code field");
    let restrict: UpdateField = serde_json::from_value(json!({
        "expected_version": code.version,
        "read_permission": CODE_READ,
    }))
    .expect("update");
    world
        .admin
        .update_field(VISIT, CODE, restrict, context())
        .await
        .expect("restricted");
    world.sync().await;
    let body = world.conflicts().await;
    let text = body.to_string();
    assert!(!text.contains("secret"), "{text}");
    assert!(!text.contains(CODE), "{text}");
    let entry = &body["data"][0];
    assert_eq!(entry["fields"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(field(entry, STATUS)["mine"], "in_progress");
    // Naming the hidden field is refused like any field not in conflict.
    let (status, refused) = world
        .settle(
            &visit.public_id,
            json!({"choice": "fields", "fields": {STATUS: "mine", CODE: "mine"}}),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    // Keeping mine keeps only what the member may see.
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    world.sync().await;
    let server = world.on_server(&visit.public_id).await;
    assert_eq!(server.values[STATUS], json!("in_progress"));
    assert_eq!(server.values[CODE], json!("office-secret-5522"));
    world.finish().await;
}

#[tokio::test]
async fn a_record_no_longer_available_shows_nothing_of_it() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    assert_eq!(
        world.conflicts().await["data"].as_array().map(Vec::len),
        Some(1)
    );
    // The office reassigns the visit to a colleague: on a private object it
    // leaves the member's replica.
    let current = world.on_server(&visit.public_id).await;
    world
        .admin
        .change_owner(
            VISIT,
            &visit.public_id,
            Uuid::now_v7(),
            current.version,
            context(),
        )
        .await
        .expect("reassigned");
    world.client.reconnected();
    world.sync().await;
    let body = world.conflicts().await;
    assert_eq!(
        body["data"],
        json!([{
            "object": VISIT,
            "record_id": visit.public_id,
            "held_at": body["data"][0]["held_at"],
            "available": false,
        }]),
        "{body}"
    );
    let text = body.to_string();
    for hidden in ["Boiler", "Customer cancelled", "Gate code", "cancelled"] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    // It cannot be settled, only dismissed.
    let (status, refused) = world
        .settle(&visit.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "sync.conflict_unavailable");
    let path = world.path(&format!("/sync/conflicts/custom:visit/{}", visit.public_id));
    let (status, _) = world.call("DELETE", &path, None).await;
    assert_eq!(status, 204);
    assert_eq!(world.conflicts().await["data"], json!([]));
    let (status, gone) = world.call("DELETE", &path, None).await;
    assert_eq!(status, 404, "{gone}");
    assert_eq!(gone["code"], "sync.conflict_not_held");
    world.finish().await;
}

#[tokio::test]
async fn an_available_conflict_is_settled_not_dismissed() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    let path = world.path(&format!("/sync/conflicts/custom:visit/{}", visit.public_id));
    let (status, refused) = world.call("DELETE", &path, None).await;
    assert_eq!(status, 409, "{refused}");
    assert_eq!(refused["code"], "sync.conflict_available");
    world.finish().await;
}

#[tokio::test]
async fn conflicts_are_the_members_own_in_this_workspace() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    // Another workspace is concealed, as on the server.
    let other = format!("/api/v1/workspaces/{}/sync/conflicts", Uuid::now_v7());
    let (status, body) = world.call("GET", &other, None).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["code"], "workspace.not_found");
    let other = format!(
        "/api/v1/workspaces/{}/sync/conflicts/custom:visit/{}/settle",
        Uuid::now_v7(),
        visit.public_id
    );
    let (status, _) = world
        .call("POST", &other, Some(json!({"choice": "mine"})))
        .await;
    assert_eq!(status, 404);
    // A record with no conflict held is not settled.
    let (status, body) = world
        .settle("abc000000000000000000000000000", json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 404, "{body}");
    // The replica's contributions offer the review; nothing else changed.
    let (status, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(ui["sync_conflicts"], true);
    assert_eq!(
        world.conflicts().await["data"].as_array().map(Vec::len),
        Some(1)
    );
    world.finish().await;
}
