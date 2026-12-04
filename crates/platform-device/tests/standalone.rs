//! A standalone workspace on the device (ADR 0024, "Standalone
//! workspaces"): its owner defines objects and works with records through
//! the bridge, and every route not on the allow-list is refused.

use platform_device::assistant::errors::AssistantCode;
use platform_device::assistant::{AssistantRequest, Operation};
use platform_device::capabilities::{LocalServices, PluginDeclaration};
use platform_device::{
    device_databases, Bridge, DeviceHost, LocalOwner, MemoryKeys, Mode, Workspace,
};
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::Assistant;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

struct World {
    _directory: tempfile::TempDir,
    files: Arc<platform_storage::sqlite::SqliteTenantDatabases>,
    workspace: Uuid,
    owner: Uuid,
    bridge: Bridge,
}

impl World {
    fn new() -> Self {
        Self::with_services(&LocalServices::default())
    }

    /// A workspace in a shell whose local services are `services`.
    fn with_services(services: &LocalServices) -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let files = device_databases(directory.path(), Arc::new(MemoryKeys::new()));
        let workspace = Uuid::now_v7();
        let owner = Uuid::now_v7();
        let host = DeviceHost::standalone(
            Arc::new(SqliteObjectStore::new(files.clone())),
            workspace,
            LocalOwner {
                user_id: owner,
                display_name: "Ada Lovelace".into(),
                role_id: Uuid::now_v7(),
            },
            Workspace {
                name: "My notebook".into(),
            },
        );
        assert_eq!(host.mode(), Mode::Standalone);
        // A standalone workspace takes no local capability, so these
        // leave it as it was.
        let host = host
            .with_route_context(services.routes().clone())
            .with_feed(services.feed().open(workspace));
        Self {
            _directory: directory,
            files,
            workspace,
            owner,
            bridge: Bridge::new(host),
        }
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
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, value)
    }

    async fn ok(&self, method: &str, rest: &str, body: Option<Value>) -> Value {
        let (status, value) = self.call(method, &self.path(rest), body).await;
        assert!(
            (200..300).contains(&status),
            "{method} {rest}: {status} {value}"
        );
        value
    }

    async fn finish(self) {
        self.files.close_all().await;
    }
}

#[tokio::test]
async fn the_owner_defines_objects_and_works_with_records() {
    let world = World::new();

    let (_, me) = world.call("GET", "/api/v1/me", None).await;
    assert_eq!(me["user"]["id"], json!(world.owner));
    let (_, workspaces) = world.call("GET", "/api/v1/workspaces", None).await;
    assert_eq!(workspaces["data"][0]["mode"], "local");
    assert_eq!(workspaces["data"][0]["name"], "My notebook");

    // Defined on the device: an object, a field, a formula and a rule.
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "ticket", "label": "Ticket", "plural_label": "Tickets", "searchable": true})),
        )
        .await;
    world
        .ok(
            "POST",
            "/objects/custom:ticket/fields",
            Some(json!({"name": "hours", "label": "Hours", "field_type": "number", "scale": 0})),
        )
        .await;
    world
        .ok(
            "POST",
            "/objects/custom:ticket/fields",
            Some(json!({
                "name": "minutes", "label": "Minutes", "field_type": "formula",
                "formula": "custom:hours * 60", "formula_type": "number", "scale": 0,
            })),
        )
        .await;
    world
        .ok(
            "POST",
            "/objects/custom:ticket/validation-rules",
            Some(json!({
                "name": "no_negative_hours", "condition": "custom:hours < 0",
                "message": "Hours cannot be negative", "error_field": "custom:hours",
            })),
        )
        .await;

    let ui = world.ok("GET", "/ui/contributions", None).await;
    assert_eq!(ui["mode"], "local");
    assert!(ui.get("route_context").is_none(), "{ui}");
    let permissions: Vec<&str> = ui["permissions"]
        .as_array()
        .expect("permissions")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(permissions.contains(&"objects.manage"), "{ui}");
    assert!(!permissions.contains(&"reports.manage"), "{ui}");
    // Reports are not served here, so they are not in the navigation
    // either; the object just defined is.
    let routes: Vec<&str> = ui["navigation"]
        .as_array()
        .expect("navigation")
        .iter()
        .filter_map(|entry| entry["route"].as_str())
        .collect();
    assert_eq!(routes, ["/o/custom:ticket"], "{ui}");

    // Records, with the rule and the formula applied by the engine.
    let (status, refused) = world
        .call(
            "POST",
            &world.path("/objects/custom:ticket/records"),
            Some(json!({"name": "Broken", "custom:hours": -1})),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["errors"][0]["code"], "records.validation_rule");
    let created = world
        .ok(
            "POST",
            "/objects/custom:ticket/records",
            Some(json!({"name": "Printer jam", "custom:hours": 2})),
        )
        .await;
    let id = created["id"].as_str().expect("id").to_owned();
    let record = world
        .ok("GET", &format!("/objects/custom:ticket/records/{id}"), None)
        .await;
    assert_eq!(record["custom:minutes"], json!(120.0), "{record}");
    assert_eq!(record["owner"]["id"], json!(world.owner), "{record}");
    assert_eq!(record["owner"]["name"], "Ada Lovelace", "{record}");

    let found = world.ok("GET", "/search?q=Printer", None).await;
    assert!(found.to_string().contains(&id), "{found}");
    world
        .ok(
            "GET",
            &format!("/objects/custom:ticket/records/{id}/history"),
            None,
        )
        .await;
    world
        .ok(
            "DELETE",
            &format!(
                "/objects/custom:ticket/records/{id}?expected_version={}",
                record["version"]
            ),
            None,
        )
        .await;
    world
        .ok(
            "POST",
            &format!(
                "/objects/custom:ticket/records/{id}/undelete?expected_version={}",
                record["version"].as_i64().expect("version") + 1
            ),
            None,
        )
        .await;
    let restored = world
        .ok("GET", &format!("/objects/custom:ticket/records/{id}"), None)
        .await;
    assert_eq!(restored["is_deleted"], false, "{restored}");
    world.finish().await;
}

/// Every route the bridge serves, with whether a standalone workspace
/// serves it. `{o}` is an object, `{r}` a record and `_` any other segment.
const ROUTES: &[(&str, &str, bool)] = &[
    ("GET", "/api/v1/me", true),
    ("GET", "/api/v1/workspaces", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/ui/contributions",
        true,
    ),
    ("POST", "/api/v1/workspaces/:workspace_id/ui/route", false),
    ("GET", "/api/v1/workspaces/:workspace_id/users", true),
    ("GET", "/api/v1/workspaces/:workspace_id/roles", true),
    ("GET", "/api/v1/workspaces/:workspace_id/objects", true),
    ("POST", "/api/v1/workspaces/:workspace_id/objects", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/draft-settings",
        false,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/objects/draft-settings",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object",
        true,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/fields",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/field-permissions",
        false,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/fields/:field",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/fields/:field",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/validation-rules",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/validation-rules",
        true,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/validation-rules/:rule",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/validation-rules/:rule",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions",
        false,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions/:action",
        false,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions/:action",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/assistant-policy",
        false,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/assistant-policy",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/assistant-policy",
        false,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/assistant-policy",
        false,
    ),
    ("GET", "/api/v1/workspaces/:workspace_id/reports", false),
    ("POST", "/api/v1/workspaces/:workspace_id/reports", false),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/reports/:report",
        false,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/reports/:report",
        false,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/reports/:report",
        false,
    ),
    ("POST", "/api/v1/workspaces/:workspace_id/composite", false),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/sync/revocations",
        false,
    ),
    ("POST", "/api/v1/workspaces/:workspace_id/bulk", false),
    ("GET", "/api/v1/workspaces/:workspace_id/bulk/:job", false),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/bulk/:job/results",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/bulk/:job/abort",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations",
        false,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations/:automation",
        false,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations/:automation",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations/:automation/runs",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations/:automation/jobs",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations/:automation/jobs/:job/retry",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/automations/:automation/jobs/:job/cancel",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/permissions",
        false,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/objects/:object/permissions/:role_id",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record",
        true,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/undelete",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/archive",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/unarchive",
        false,
    ),
    ("GET", "/api/v1/workspaces/:workspace_id/search", true),
    ("GET", "/api/v1/workspaces/:workspace_id/query", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/changes",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/changes/stream",
        false,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/related",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/related/:child/:field",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/timeline",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/fields/:field/candidates",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/history",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/activity",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/sharing",
        false,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/sharing/:kind/:grantee",
        false,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/sharing/:kind/:grantee",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/owner",
        false,
    ),
];

/// The route paths a source file declares: each string literal starting
/// `/api/v1/`.
fn declared_paths(source: &str) -> Vec<String> {
    source
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|literal| literal.starts_with("/api/v1/"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_route_the_bridge_serves_is_classified() {
    let mut declared = declared_paths(include_str!("../../platform-objects-http/src/lib.rs"));
    declared.extend(
        declared_paths(include_str!("../src/lib.rs"))
            .into_iter()
            .filter(|path| !path.ends_with('/')),
    );
    for path in declared {
        assert!(
            ROUTES.iter().any(|(_, route, _)| *route == path),
            "{path} is served by the bridge but not classified for a standalone workspace"
        );
    }
}

#[tokio::test]
async fn only_the_allow_list_is_served_in_a_standalone_workspace() {
    let world = World::new();
    for (method, route, served) in ROUTES {
        let path = route
            .replace(":workspace_id", &world.workspace.to_string())
            .replace(":object", "custom:ticket")
            .replace(":record", "tic0000000000001")
            .split('/')
            .map(|segment| match segment.strip_prefix(':') {
                Some(_) => "x",
                None => segment,
            })
            .collect::<Vec<_>>()
            .join("/");
        let (status, body) = world.call(method, &path, Some(json!({}))).await;
        let refused = status == 403 && body["code"] == "local.unavailable";
        assert_eq!(
            refused, !served,
            "{method} {route}: {status} {body} (served: {served})"
        );
    }
    world.finish().await;
}

/// A local workspace gives the shell's local capabilities nothing: the
/// assistant stays signed out, and the change feed and the route context
/// carry nothing from it, even to a plugin that declared them.
#[tokio::test]
async fn a_standalone_workspace_gives_local_capabilities_nothing() {
    let services = LocalServices::with_assistant(
        platform_device::feed::ReplicaFeed::default(),
        platform_device::route::RouteContext::new(),
        Some(Assistant::Siri),
        Arc::new(platform_device::assistant::confirm::SystemClock),
    );
    let world = World::with_services(&services);
    let grant = services.grant(
        &PluginDeclaration::new(
            "probe",
            &[
                "device.assistant",
                "device.replica_changes",
                "device.route_context",
            ],
        )
        .expect("declaration"),
    );
    let mut changes = grant.replica_changes().expect("declared");
    while changes.try_next().is_some() {}

    services.assistant().open(&world.bridge, None);
    let refused = grant
        .assistant()
        .expect("declared")
        .call(AssistantRequest::new(
            Assistant::Siri,
            true,
            Operation::Describe,
        ))
        .await
        .into_result()
        .expect_err("no assistant in a local workspace");
    assert_eq!(refused.code, AssistantCode::SignedOut);

    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "ticket", "label": "Ticket", "plural_label": "Tickets"})),
        )
        .await;
    world
        .ok(
            "POST",
            "/objects/custom:ticket/records",
            Some(json!({"name": "Printer jam"})),
        )
        .await;
    let (status, _) = world
        .call(
            "POST",
            &world.path("/ui/route"),
            Some(json!({"path": "/objects/custom:ticket"})),
        )
        .await;
    assert_eq!(status, 403);
    assert_eq!(changes.try_next(), None);
    assert_eq!(services.routes().current(), None);
    world.finish().await;
}
