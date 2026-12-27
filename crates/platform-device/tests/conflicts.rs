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
    files: [Arc<SqliteTenantDatabases>; 2],
    workspace: Uuid,
    member_id: Uuid,
    office_id: Uuid,
    admin: ObjectService,
    /// The device's replica engine, as the member.
    engine: ObjectService,
    client: SyncClient<HttpTransport>,
    bridge: Bridge,
}

fn text_field(name: &str) -> CreateField {
    serde_json::from_value(json!({"name": name, "label": name, "field_type": "text"}))
        .expect("field")
}

impl World {
    async fn new() -> Self {
        Self::build(SharingModel::Private, &[]).await
    }

    /// A world whose visits are shared as `sharing`, with the member holding
    /// `permissions` on the device.
    async fn build(sharing: SharingModel, permissions: &[&str]) -> Self {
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
                    sharing_model: Some(sharing),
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
            ObjectCaller::new(
                workspace,
                member_id,
                permissions.iter().map(|name| (*name).to_owned()).collect(),
                vec![role],
            ),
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
        let device = engine.clone();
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
            engine: device,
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

    /// The office restricts a field: `key` is `read_permission` or
    /// `write_permission`, and the member holds neither.
    async fn restrict(&self, name: &str, key: &str) {
        let definition = self
            .admin
            .describe(VISIT)
            .await
            .expect("describe")
            .0
            .fields
            .into_iter()
            .find(|field| field.api_name == name)
            .expect("field");
        let change: UpdateField = serde_json::from_value(json!({
            "expected_version": definition.version,
            key: CODE_READ,
        }))
        .expect("update");
        self.admin
            .update_field(VISIT, name, change, context())
            .await
            .expect("restricted");
    }

    /// The device's copy of a record.
    async fn local(&self, id: &str) -> Record {
        self.engine
            .get_record(VISIT, id, true)
            .await
            .expect("device copy")
    }

    async fn dismiss(&self, id: &str) -> (u16, Value) {
        self.call(
            "DELETE",
            &self.path(&format!("/sync/conflicts/custom:visit/{id}")),
            None,
        )
        .await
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
    // The member's unsent change to the field left the device with the
    // field (ADR 0024, "Fields that leave and return"): nothing of it is
    // held, so nothing is counted.
    assert_eq!(entry["hidden"], 0, "{body}");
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
            "kept_draft": body["data"][0]["kept_draft"],
        }]),
        "{body}"
    );
    // The member's changes were kept as their draft, which the entry names.
    let drafts = world.engine.local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    assert_eq!(drafts[0].kind, "kept");
    assert_eq!(
        body["data"][0]["kept_draft"],
        json!(drafts[0].id.to_string())
    );
    let text = body.to_string();
    for hidden in [
        "Boiler",
        "Customer cancelled",
        "Cancelled",
        "cancelled",
        "Ring twice",
    ] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    // Syncing again brings nothing of it back.
    world.sync().await;
    assert_eq!(world.conflicts().await, body);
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
    // Removing the conflict leaves the kept draft.
    assert_eq!(world.engine.local_drafts().await.expect("drafts").len(), 1);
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

/// Visits the member owns, all taken by the device before any is edited.
async fn visits(world: &World, count: usize) -> Vec<String> {
    let mut ids = Vec::new();
    for _ in 0..count {
        let made = world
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
        world
            .admin
            .change_owner(
                VISIT,
                &made.public_id,
                world.member_id,
                made.version,
                context(),
            )
            .await
            .expect("owned by the member");
        ids.push(made.public_id);
    }
    world.sync().await;
    ids
}

fn entry_for<'a>(body: &'a Value, id: &str) -> &'a Value {
    body["data"]
        .as_array()
        .and_then(|data| data.iter().find(|entry| entry["record_id"] == id))
        .unwrap_or(&Value::Null)
}

/// Review finding 1: the office reassigned a visit the member can still
/// read, so they may no longer change it. Every way of settling it works;
/// what they may no longer change is dropped and named.
#[tokio::test]
async fn a_reassigned_record_the_member_still_reads_settles_either_way() {
    let world = World::build(SharingModel::Read, &[]).await;
    let ids = visits(&world, 2).await;
    for id in &ids {
        world
            .edit_on_device(
                id,
                json!({STATUS: "in_progress", NOTE: "Gate code changed"}),
            )
            .await;
    }
    for id in &ids {
        world.edit_at_office(id, json!({STATUS: "cancelled"})).await;
        let current = world.on_server(id).await;
        world
            .admin
            .change_owner(VISIT, id, Uuid::now_v7(), current.version, context())
            .await
            .expect("reassigned");
    }
    world.sync().await;
    let body = world.conflicts().await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(2), "{body}");
    for id in &ids {
        let entry = entry_for(&body, id);
        assert_eq!(entry["available"], true, "{entry}");
        assert_eq!(field(entry, STATUS)["editable"], false, "{entry}");
    }
    let (status, settled) = world.settle(&ids[0], json!({"choice": "office"})).await;
    assert_eq!(status, 200, "{settled}");
    let (status, settled) = world.settle(&ids[1], json!({"choice": "mine"})).await;
    assert_eq!(status, 200, "{settled}");
    assert_eq!(
        settled["dropped"],
        json!([{"field": NOTE, "label": "note"}]),
        "{settled}"
    );
    assert_eq!(world.conflicts().await["data"], json!([]));
    world.sync().await;
    for id in &ids {
        let server = world.on_server(id).await;
        assert_eq!(server.values[STATUS], json!("cancelled"));
        assert_eq!(server.values[NOTE], json!("Ring twice"));
        assert_eq!(world.member_updates_audited(id).await, 0);
    }
    world.finish().await;
}

/// Codex thread 5015628582: a change only the member made, to a field they
/// may no longer write, never fails the settle. Since edits are handed back
/// (ADR 0024 §3) it is no longer dropped there either: the sync that hears
/// of the field hands the edit back as the member's draft before the
/// conflict is held, so the review has nothing of it to drop and what they
/// typed is kept.
#[tokio::test]
async fn a_change_the_member_may_no_longer_make_is_handed_back_not_refused() {
    let world = World::new().await;
    let visit = world.visit().await;
    world
        .edit_on_device(
            &visit.public_id,
            json!({STATUS: "in_progress", CODE: "4471"}),
        )
        .await;
    world
        .edit_at_office(&visit.public_id, json!({STATUS: "cancelled"}))
        .await;
    world.restrict(CODE, "write_permission").await;
    world.sync().await;
    assert_eq!(
        world.local(&visit.public_id).await.values[CODE],
        json!("1234")
    );
    let drafts = world.engine.local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    assert_eq!(
        drafts[0].key,
        platform_objects::returned_draft_key(VISIT, &visit.public_id)
    );
    assert_eq!(
        drafts[0].document["kept"],
        json!({"reason": "not_writable", "counted": true, "values": {CODE: {"label": "code", "type": "text", "value": "4471"}}})
    );
    let (_, notices) = world
        .call("GET", &world.path("/drafts/notices"), None)
        .await;
    assert_eq!(notices["returned"], json!(1), "{notices}");
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    assert_eq!(settled["dropped"], json!([]));
    assert_eq!(settled["hidden"], 0);
    world.sync().await;
    let server = world.on_server(&visit.public_id).await;
    assert_eq!(server.values[STATUS], json!("in_progress"));
    assert_eq!(server.values[CODE], json!("1234"));
    assert_eq!(world.member_updates_audited(&visit.public_id).await, 1);
    // Settling kept the draft: it is the member's until they discard it.
    assert_eq!(world.engine.local_drafts().await.expect("drafts").len(), 1);
    world.finish().await;
}

/// The settle's own check stands for a restriction the device holds
/// before any sync has handed the edit back (its definitions took it while
/// the conflict was already held, say): the change is dropped and named,
/// never sent and never a failure.
#[tokio::test]
async fn a_settle_drops_and_names_a_change_restricted_after_the_conflict_was_held() {
    let world = World::new().await;
    let visit = world.visit().await;
    world
        .edit_on_device(
            &visit.public_id,
            json!({STATUS: "in_progress", CODE: "4471"}),
        )
        .await;
    world
        .edit_at_office(&visit.public_id, json!({STATUS: "cancelled"}))
        .await;
    world.sync().await;
    assert_eq!(
        world.conflicts().await["data"].as_array().map(Vec::len),
        Some(1)
    );
    // On the device's copy of the definitions directly: no sync runs
    // between the restriction and the settle, so nothing is handed back.
    let pool = world.files[1].pool(world.workspace).await.expect("pool");
    let restricted = sqlx::query(
        "UPDATE field_definitions SET write_permission = 'custom.visits.code.write' \
         WHERE api_name = ?1",
    )
    .bind(CODE)
    .execute(&pool)
    .await
    .expect("restricted");
    assert_eq!(restricted.rows_affected(), 1);
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    assert_eq!(
        settled["dropped"],
        json!([{"field": CODE, "label": "code"}])
    );
    assert_eq!(settled["hidden"], 0);
    assert!(world
        .engine
        .local_drafts()
        .await
        .expect("drafts")
        .is_empty());
    world.sync().await;
    let server = world.on_server(&visit.public_id).await;
    assert_eq!(server.values[STATUS], json!("in_progress"));
    assert_eq!(server.values[CODE], json!("1234"));
    assert_eq!(world.member_updates_audited(&visit.public_id).await, 1);
    world.finish().await;
}

/// Review finding 3: a settle the object's rules refuse answers with the
/// issues, for the member to read; taking the office's copy still settles.
#[tokio::test]
async fn a_settle_the_rules_refuse_answers_with_its_issues() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    world
        .admin
        .create_validation_rule(
            VISIT,
            CreateValidationRule {
                name: "no_late_starts".into(),
                description: None,
                condition: "custom:status = \"in_progress\"".into(),
                message: "A cancelled visit can't be started".into(),
                error_field: Some(STATUS.into()),
                active: Some(true),
            },
            context(),
        )
        .await
        .expect("rule");
    world.sync().await;
    let (status, refused) = world
        .settle(&visit.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "validation.failed", "{refused}");
    assert_eq!(refused["errors"][0]["field"], STATUS, "{refused}");
    assert_eq!(
        world.conflicts().await["data"].as_array().map(Vec::len),
        Some(1)
    );
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "office"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    assert_eq!(world.conflicts().await["data"], json!([]));
    world.finish().await;
}

/// Review finding 5: a delete against an edit, both ways, and every way of
/// answering it.
#[tokio::test]
async fn a_deletion_against_an_edit_is_confirmed_or_undone() {
    let world = World::new().await;
    let ids = visits(&world, 6).await;
    // Deleted here while the office edited: 0 to 3.
    for id in &ids[..4] {
        let local = world.local(id).await;
        world
            .engine
            .delete_record(VISIT, id, local.version, context())
            .await
            .expect("deleted on the device");
    }
    // Edited here while the office deleted: 4 and 5.
    for id in &ids[4..] {
        world
            .edit_on_device(id, json!({NOTE: "Gate code changed"}))
            .await;
    }
    for id in &ids[..4] {
        world.edit_at_office(id, json!({STATUS: "cancelled"})).await;
    }
    for id in &ids[4..] {
        let current = world.on_server(id).await;
        world
            .admin
            .delete_record(VISIT, id, current.version, context())
            .await
            .expect("deleted at the office");
    }
    world.sync().await;
    let body = world.conflicts().await;
    for id in &ids[..4] {
        assert_eq!(entry_for(&body, id)["deletion"], "deleted_here", "{body}");
    }
    for id in &ids[4..] {
        assert_eq!(
            entry_for(&body, id)["deletion"],
            "deleted_on_server",
            "{body}"
        );
    }
    // Per field, the deletion needs an answer.
    let (status, refused) = world
        .settle(&ids[3], json!({"choice": "fields", "fields": {}}))
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "sync.choice_invalid");
    let answers = [
        (json!({"choice": "mine"}), true),
        (json!({"choice": "office"}), false),
        (
            json!({"choice": "fields", "fields": {}, "keep_deletion": true}),
            true,
        ),
        (
            json!({"choice": "fields", "fields": {}, "keep_deletion": false}),
            false,
        ),
        (json!({"choice": "mine"}), false),
        (json!({"choice": "office"}), true),
    ];
    for (id, (choice, deleted)) in ids.iter().zip(answers) {
        let (status, settled) = world.settle(id, choice.clone()).await;
        assert_eq!(status, 200, "{choice}: {settled}");
        assert_eq!(settled["deleted"], deleted, "{choice}: {settled}");
    }
    assert_eq!(world.conflicts().await["data"], json!([]));
    world.sync().await;
    for (index, id) in ids.iter().enumerate() {
        let server = world.on_server(id).await;
        let deleted = matches!(index, 0 | 2 | 5);
        assert_eq!(server.deleted_at.is_some(), deleted, "visit {index}");
    }
    // Restored with the member's note, which pushed as theirs.
    assert_eq!(
        world.on_server(&ids[4]).await.values[NOTE],
        json!("Gate code changed")
    );
    world.finish().await;
}

/// Review finding 5: a locked replica answers none of the routes.
#[tokio::test]
async fn a_locked_replica_answers_no_conflict_route() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    world
        .engine
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    for (method, path, body) in [
        ("GET", world.path("/sync/conflicts"), None),
        (
            "POST",
            world.path(&format!(
                "/sync/conflicts/custom:visit/{}/settle",
                visit.public_id
            )),
            Some(json!({"choice": "mine"})),
        ),
        (
            "DELETE",
            world.path(&format!("/sync/conflicts/custom:visit/{}", visit.public_id)),
            None,
        ),
    ] {
        let (status, answer) = world.call(method, &path, body).await;
        assert_eq!(status, 409, "{method}: {answer}");
        assert_eq!(answer["code"], "sync.lease_expired", "{method}");
    }
    world.finish().await;
}

/// Review findings 5 and 6: held again, a conflict keeps when it was first
/// held and takes the office's newer copy; settled offline and refused
/// again, it is held again.
#[tokio::test]
async fn a_conflict_held_again_keeps_its_place_and_takes_the_newer_copy() {
    let world = World::new().await;
    let first = world.cancelled_visit().await;
    let second = world.cancelled_visit().await;
    let before = world.conflicts().await;
    let order = |body: &Value| -> Vec<(Value, Value)> {
        body["data"]
            .as_array()
            .map(|data| {
                data.iter()
                    .map(|entry| (entry["record_id"].clone(), entry["held_at"].clone()))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert_eq!(order(&before).len(), 2);
    // The office changes the first again: held again, in the same place.
    world
        .edit_at_office(&first.public_id, json!({NOTE: "Rebooked for January"}))
        .await;
    world.sync().await;
    world.sync().await;
    let after = world.conflicts().await;
    assert_eq!(order(&after), order(&before), "{after}");
    assert_eq!(
        field(entry_for(&after, &first.public_id), NOTE)["office"],
        "Rebooked for January"
    );
    // Settled offline, then the office changes it once more before the
    // push: the push is refused and the conflict is held again.
    let (status, settled) = world
        .settle(&second.public_id, json!({"choice": "mine"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    world
        .edit_at_office(&second.public_id, json!({STATUS: "scheduled"}))
        .await;
    world.sync().await;
    let again = world.conflicts().await;
    let entry = entry_for(&again, &second.public_id);
    assert_eq!(field(entry, STATUS)["office"], "scheduled", "{again}");
    assert_eq!(field(entry, STATUS)["mine"], "in_progress", "{again}");
    assert_eq!(world.member_updates_audited(&second.public_id).await, 0);
    world.finish().await;
}

/// Review finding 5: the owner, both ways changed, is the member's to keep
/// only while they may transfer the record.
#[tokio::test]
async fn an_owner_conflict_is_choosable_only_with_transfer_rights() {
    for (permissions, editable) in [
        (&[][..], false),
        (&[RECORDS_MODIFY_ALL_PERMISSION][..], true),
    ] {
        let world = World::build(SharingModel::Read, permissions).await;
        let visit = world.visit().await;
        let local = world.local(&visit.public_id).await;
        world
            .engine
            .change_owner(
                VISIT,
                &visit.public_id,
                world.office_id,
                local.version,
                context(),
            )
            .await
            .expect("handed to the office on the device");
        let current = world.on_server(&visit.public_id).await;
        let colleague = Uuid::now_v7();
        world
            .admin
            .change_owner(
                VISIT,
                &visit.public_id,
                colleague,
                current.version,
                context(),
            )
            .await
            .expect("reassigned at the office");
        world.sync().await;
        let body = world.conflicts().await;
        let owner = field(&body["data"][0], "owner");
        assert_eq!(owner["editable"], editable, "{body}");
        assert_eq!(owner["office"], json!(colleague));
        if !editable {
            let (status, settled) = world
                .settle(&visit.public_id, json!({"choice": "mine"}))
                .await;
            assert_eq!(status, 200, "{settled}");
            world.sync().await;
            assert_eq!(
                world.on_server(&visit.public_id).await.owner_id,
                Some(colleague)
            );
        }
        world.finish().await;
    }
}

/// Review findings 5 and 8: the member's change to a field they may no
/// longer read is never shown; a conflict on such fields alone is never
/// held, since the device no longer has the field, and the office's value
/// stands. The change leaves the device with the field (ADR 0024, "Fields
/// that leave and return"), so the review has none to count: the member is
/// told by the notice count instead, with no field and no value named, and
/// the count goes once the shell says it showed it.
#[tokio::test]
async fn changes_to_fields_that_left_are_counted_for_a_notice_not_reviewed() {
    let world = World::new().await;
    let ids = visits(&world, 2).await;
    world
        .edit_on_device(
            &ids[0],
            json!({STATUS: "in_progress", CODE: "my-secret-9911"}),
        )
        .await;
    world
        .edit_on_device(&ids[1], json!({CODE: "my-secret-7733"}))
        .await;
    world
        .edit_at_office(&ids[0], json!({STATUS: "cancelled"}))
        .await;
    world
        .edit_at_office(&ids[1], json!({CODE: "office-secret-5522"}))
        .await;
    world.restrict(CODE, "read_permission").await;
    world.sync().await;
    let body = world.conflicts().await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");
    let entry = entry_for(&body, &ids[0]);
    assert_eq!(entry["fields"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(entry["hidden"], 0, "{body}");
    assert!(!body.to_string().contains("secret"));
    assert!(!body.to_string().contains(CODE));
    let (status, notices) = world
        .call("GET", &world.path("/drafts/notices"), None)
        .await;
    assert_eq!(status, 200, "{notices}");
    assert_eq!(
        notices,
        json!({"expired": 0, "dropped": 2, "kept": 0, "returned": 0, "unrestored": 0}),
        "one unsent change on each visit"
    );
    let (status, left) = world
        .call(
            "POST",
            &world.path("/drafts/notices"),
            Some(json!({"dropped": 2})),
        )
        .await;
    assert_eq!(status, 200, "{left}");
    assert_eq!(
        left,
        json!({"expired": 0, "dropped": 0, "kept": 0, "returned": 0, "unrestored": 0})
    );
    let (status, settled) = world
        .settle(
            &ids[0],
            json!({"choice": "fields", "fields": {STATUS: "mine"}}),
        )
        .await;
    assert_eq!(status, 200, "{settled}");
    assert_eq!(settled["hidden"], 0, "{settled}");
    assert_eq!(settled["dropped"], json!([]));
    world.sync().await;
    assert_eq!(world.on_server(&ids[0]).await.values[CODE], json!("1234"));
    assert_eq!(
        world.on_server(&ids[1]).await.values[CODE],
        json!("office-secret-5522")
    );
    world.finish().await;
}

/// Review finding 5: a held record purged from the device's recycle bin is
/// no longer available.
#[tokio::test]
async fn a_purged_record_is_no_longer_available() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    let local = world.local(&visit.public_id).await;
    world
        .engine
        .delete_record(VISIT, &visit.public_id, local.version, context())
        .await
        .expect("deleted on the device");
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(world.files[1].clone()));
    purge_recycle_bin(
        store,
        world.workspace,
        chrono::Utc::now() + chrono::Duration::days(400),
        std::time::Duration::from_secs(30),
    )
    .await
    .expect("purged");
    // Drafts that look like this record's kept one but are not: another
    // member's, and the member's own of another kind.
    let pool = world.files[1].pool(world.workspace).await.expect("pool");
    let key = format!("[\"kept\",\"{VISIT}\",\"{}\"]", visit.public_id);
    let document = json!({"format": 1, "kept": {"reason": "access_lost", "values": {}, "local_record": local.id.to_string()}}).to_string();
    for (member, kind) in [(Uuid::now_v7(), "kept"), (world.member_id, "edit")] {
        sqlx::query(
            "INSERT INTO replica_drafts (tenant_id, member_id, draft_id, draft_key, kind, object, \
             changed_at_ms, revision, writer, size, document) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, 1, 'replica', 1, ?7)",
        )
        .bind(world.workspace.to_string())
        .bind(member.to_string())
        .bind(Uuid::now_v7().to_string())
        .bind(&key)
        .bind(kind)
        .bind(VISIT)
        .bind(&document)
        .execute(&pool)
        .await
        .expect("draft");
    }
    let body = world.conflicts().await;
    assert_eq!(body["data"][0]["available"], false, "{body}");
    // Nothing was kept for a record purged on the device, so the entry
    // says nothing of a draft.
    assert!(body["data"][0].get("kept_draft").is_none(), "{body}");
    assert!(!body.to_string().contains("Customer cancelled"), "{body}");
    let (status, _) = world.dismiss(&visit.public_id).await;
    assert_eq!(status, 204);
    world.finish().await;
}

/// The cancelled visit, reassigned at the office so it leaves the device
/// with the member's changes kept as their draft.
async fn left_with_kept_draft(world: &World) -> Record {
    let visit = world.cancelled_visit().await;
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
    visit
}

/// A record that left with its conflict still listed, came back and was
/// held again settles without the member first removing the old card.
#[tokio::test]
async fn a_record_held_again_settles_while_its_old_card_is_listed() {
    let world = World::new().await;
    let visit = left_with_kept_draft(&world).await;
    let current = world.on_server(&visit.public_id).await;
    world
        .admin
        .change_owner(
            VISIT,
            &visit.public_id,
            world.member_id,
            current.version,
            context(),
        )
        .await
        .expect("given back");
    world.client.reconnected();
    world.sync().await;
    world
        .edit_on_device(&visit.public_id, json!({STATUS: "in_progress"}))
        .await;
    world
        .edit_at_office(&visit.public_id, json!({STATUS: "scheduled"}))
        .await;
    world.sync().await;
    let body = world.conflicts().await;
    let data = body["data"].as_array().expect("data");
    assert_eq!(data.len(), 2, "{body}");
    let (status, settled) = world
        .settle(&visit.public_id, json!({"choice": "office"}))
        .await;
    assert_eq!(status, 200, "{settled}");
    // The old card stays until the member removes it, with its kept draft.
    let body = world.conflicts().await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(body["data"][0]["available"], false);
    assert!(body["data"][0]["kept_draft"].is_string(), "{body}");
    world.finish().await;
}

/// A record that left twice, its first card never removed, has two cards
/// and no current record. Removing one takes the older; the other stays
/// and names the draft kept by the later departure.
#[tokio::test]
async fn of_two_cards_for_a_record_that_left_twice_removing_one_keeps_the_other() {
    let world = World::new().await;
    let visit = left_with_kept_draft(&world).await;
    let current = world.on_server(&visit.public_id).await;
    world
        .admin
        .change_owner(
            VISIT,
            &visit.public_id,
            world.member_id,
            current.version,
            context(),
        )
        .await
        .expect("given back");
    world.client.reconnected();
    world.sync().await;
    world
        .edit_on_device(&visit.public_id, json!({STATUS: "in_progress"}))
        .await;
    world
        .edit_at_office(&visit.public_id, json!({STATUS: "scheduled"}))
        .await;
    world.sync().await;
    // It leaves again, with the member's held change kept.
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
        .expect("reassigned again");
    world.client.reconnected();
    world.sync().await;
    let body = world.conflicts().await;
    let data = body["data"].as_array().expect("data");
    assert_eq!(data.len(), 2, "{body}");
    assert!(
        data.iter().all(|entry| entry["available"] == false),
        "{body}"
    );
    let drafts = world.engine.local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1);
    let kept = json!(drafts[0].id.to_string());
    assert_eq!(data[1]["kept_draft"], kept, "{body}");
    let (status, _) = world.dismiss(&visit.public_id).await;
    assert_eq!(status, 204);
    let body = world.conflicts().await;
    assert_eq!(body["data"].as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(body["data"][0]["kept_draft"], kept, "{body}");
    world.finish().await;
}

/// A kept draft made before drafts recorded the local record that left
/// is still named, as it was then.
#[tokio::test]
async fn a_kept_draft_from_before_the_upgrade_is_still_named() {
    let world = World::new().await;
    left_with_kept_draft(&world).await;
    let pool = world.files[1].pool(world.workspace).await.expect("pool");
    sqlx::query(
        "UPDATE replica_drafts SET document = json_remove(document, '$.kept.local_record') \
         WHERE kind = 'kept'",
    )
    .execute(&pool)
    .await
    .expect("as before");
    let body = world.conflicts().await;
    let drafts = world.engine.local_drafts().await.expect("drafts");
    assert_eq!(
        body["data"][0]["kept_draft"],
        json!(drafts[0].id.to_string()),
        "{body}"
    );
    world.finish().await;
}

/// While the lease is locked, drafts are not open, so no conflict names
/// one.
#[tokio::test]
async fn a_locked_lease_names_no_kept_draft() {
    let world = World::new().await;
    left_with_kept_draft(&world).await;
    world
        .engine
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    let held = world.engine.held_conflicts().await.expect("held");
    assert_eq!(held.len(), 1);
    assert!(held[0].review.is_none());
    assert_eq!(held[0].kept_draft, None);
    world.finish().await;
}

/// A kept draft whose document cannot be read is not named, and the rest
/// of the list still answers.
#[tokio::test]
async fn an_unreadable_kept_draft_does_not_fail_the_list() {
    let world = World::new().await;
    left_with_kept_draft(&world).await;
    let pool = world.files[1].pool(world.workspace).await.expect("pool");
    sqlx::query("UPDATE replica_drafts SET document = 'not json', draft_id = 'not an id' WHERE kind = 'kept'")
        .execute(&pool)
        .await
        .expect("unreadable");
    let (status, body) = world
        .call("GET", &world.path("/sync/conflicts"), None)
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"][0]["available"], false, "{body}");
    assert!(body["data"][0].get("kept_draft").is_none(), "{body}");
    world.finish().await;
}

/// A kept draft is named only for the departure that kept it: a record
/// that left (kept draft), came back, was held again and then left keeping
/// nothing says its changes were not sent, never that an earlier draft
/// kept them.
#[tokio::test]
async fn an_earlier_kept_draft_is_not_named_for_a_later_departure() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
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
    assert!(body["data"][0]["kept_draft"].is_string(), "{body}");
    let (status, _) = world.dismiss(&visit.public_id).await;
    assert_eq!(status, 204);
    // The office gives it back; the member and the office change it again.
    let current = world.on_server(&visit.public_id).await;
    world
        .admin
        .change_owner(
            VISIT,
            &visit.public_id,
            world.member_id,
            current.version,
            context(),
        )
        .await
        .expect("given back");
    world.client.reconnected();
    world.sync().await;
    world
        .edit_on_device(&visit.public_id, json!({STATUS: "in_progress"}))
        .await;
    world
        .edit_at_office(&visit.public_id, json!({STATUS: "scheduled"}))
        .await;
    world.sync().await;
    assert_eq!(world.conflicts().await["data"][0]["available"], true);
    // It leaves again, keeping nothing: purged from the device's bin.
    let local = world.local(&visit.public_id).await;
    world
        .engine
        .delete_record(VISIT, &visit.public_id, local.version, context())
        .await
        .expect("deleted on the device");
    let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(world.files[1].clone()));
    purge_recycle_bin(
        store,
        world.workspace,
        chrono::Utc::now() + chrono::Duration::days(400),
        std::time::Duration::from_secs(30),
    )
    .await
    .expect("purged");
    let body = world.conflicts().await;
    assert_eq!(body["data"][0]["available"], false, "{body}");
    assert!(body["data"][0].get("kept_draft").is_none(), "{body}");
    // The earlier kept draft stays the member's, on the Drafts page.
    assert_eq!(world.engine.local_drafts().await.expect("drafts").len(), 1);
    world.finish().await;
}

/// Review finding 5: a conflict on an object the office deleted is no
/// longer available.
#[tokio::test]
async fn a_conflict_on_a_deleted_object_is_no_longer_available() {
    let world = World::new().await;
    let visit = world.cancelled_visit().await;
    let (object, _) = world.admin.describe(VISIT).await.expect("describe");
    world
        .admin
        .delete_object(VISIT, object.version, context())
        .await
        .expect("object deleted");
    world.client.reconnected();
    world.sync().await;
    let body = world.conflicts().await;
    let entry = &body["data"][0];
    assert_eq!(entry["available"], false, "{body}");
    let text = body.to_string();
    for hidden in ["Boiler", "Customer cancelled"] {
        assert!(!text.contains(hidden), "{hidden} in {text}");
    }
    let (status, refused) = world
        .settle(&visit.public_id, json!({"choice": "office"}))
        .await;
    assert_eq!(status, 409, "{refused}");
    world.finish().await;
}

/// A conflict names the object and its fields in the request's language.
#[tokio::test]
async fn a_conflict_is_named_in_the_language_asked() {
    let world = World::new().await;
    let visit = world.visit().await;
    world
        .edit_on_device(&visit.public_id, json!({STATUS: "in_progress"}))
        .await;
    world
        .edit_at_office(&visit.public_id, json!({STATUS: "cancelled"}))
        .await;
    world.sync().await;
    let (object, _) = world.admin.describe(VISIT).await.expect("visit");
    let status = object.field(STATUS).expect("status");
    let pool = world.files[1].pool(world.workspace).await.expect("pool");
    for (kind, target, source, text) in [
        ("object", VISIT.to_owned(), &object.label, "Visita"),
        (
            "field",
            format!("{VISIT}#{STATUS}"),
            &status.label,
            "Estado",
        ),
    ] {
        sqlx::query(
            "INSERT INTO metadata_translations (tenant_id, kind, target, key, language, source, \
             plugin_id, plugin_version, source_text, text, updated_at) \
             VALUES (?1, ?2, ?3, 'label', 'pt', 'plugin', 'acme.visits', '1.0.0', ?4, ?5, ?6)",
        )
        .bind(world.workspace.to_string())
        .bind(kind)
        .bind(target)
        .bind(source)
        .bind(text)
        .bind("2026-12-25T00:00:00Z")
        .execute(&pool)
        .await
        .expect("a translation");
    }
    let request = http::Request::builder()
        .uri(world.path("/sync/conflicts"))
        .header("accept-language", "pt-PT")
        .body(Vec::new())
        .expect("request");
    let response = world.bridge.handle(request).await;
    let body: Value = serde_json::from_slice(response.body()).expect("json");
    let entry = &body["data"][0];
    assert_eq!(entry["object_label"], "Visita", "{body}");
    assert_eq!(field(entry, STATUS)["label"], "Estado");
    let source = world.conflicts().await;
    assert_eq!(source["data"][0]["object_label"], json!(object.label));
    drop(pool);
    world.finish().await;
}
