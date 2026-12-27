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
        // A standalone workspace takes no capability that reaches its
        // records (ADR 0054 §2), so these leave it as it was. The arrival
        // prompt's, which reaches none, works there: `tests/arrival.rs`.
        // So does the map's, which hands out only pins the shell read as
        // the owner: `tests/maps.rs`.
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

/// A guided create makes its records in one composite request, all or
/// none (ADR 0046), so a standalone workspace serves it: without it the
/// wizard's Create was refused as a permission problem.
#[tokio::test]
async fn the_owner_makes_linked_records_in_one_composite() {
    let world = World::new();
    for (name, label) in [("site", "Site"), ("job", "Job")] {
        world
            .ok(
                "POST",
                "/objects",
                Some(json!({"name": name, "label": label, "plural_label": format!("{label}s")})),
            )
            .await;
    }
    world
        .ok(
            "POST",
            "/objects/custom:job/fields",
            Some(json!({
                "name": "site", "label": "Site", "field_type": "lookup",
                "reference_object": "custom:site",
            })),
        )
        .await;
    let made = world
        .ok(
            "POST",
            "/composite",
            Some(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "r1", "object": "custom:site", "values": {"name": "89 Nursery Road"}},
                {"method": "create", "reference": "main", "object": "custom:job", "values": {"name": "Drainage", "custom:site": "@{r1.id}"}},
            ]})),
        )
        .await;
    let site = made["results"][0]["body"]["id"]
        .as_str()
        .expect("site id")
        .to_owned();
    let job = made["results"][1]["body"]["id"]
        .as_str()
        .expect("job id")
        .to_owned();
    let stored = world
        .ok("GET", &format!("/objects/custom:job/records/{job}"), None)
        .await;
    assert_eq!(stored["custom:site"], json!(site), "{stored}");

    // All or none: a failing operation leaves nothing made.
    let (status, body) = world
        .call(
            "POST",
            &world.path("/composite"),
            Some(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "r1", "object": "custom:site", "values": {"name": "Kept out"}},
                {"method": "create", "reference": "main", "object": "custom:job", "values": {"custom:site": "@{r1.id}"}},
            ]})),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body["results"][0]["body"]["code"], "composite.rolled_back",
        "{body}"
    );
    assert_eq!(body["results"][1]["status"], 400, "{body}");
    let sites = world.ok("GET", "/objects/custom:site/records", None).await;
    assert_eq!(sites["data"].as_array().map(Vec::len), Some(1), "{sites}");
    world.finish().await;
}

/// The phone's own workspace keeps drafts as a synced one does (ADR 0036
/// §10): written, read, listed, swept and discarded through the same
/// routes, with no server and no lease.
#[tokio::test]
async fn the_owner_keeps_drafts_in_a_standalone_workspace() {
    let world = World::new();
    let (status, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(status, 200, "{ui}");
    assert_eq!(ui["drafts"]["store"], "host", "{ui}");
    let id = Uuid::now_v7();
    let one = world.path(&format!("/drafts/{id}"));
    let draft = json!({
        "key": "[\"create\",\"custom:ticket\",1]",
        "kind": "create",
        "object": "custom:ticket",
        "document": {"format": 1, "fields": {"name": {"start": "", "value": "Leaking tap", "type": "text"}}},
        "expected_revision": 0,
        "writer": "tab-1",
    });
    let (status, saved) = world.call("PUT", &one, Some(draft.clone())).await;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["revision"], 1);
    // The same write again, as after a lost answer, changes nothing.
    let (status, again) = world.call("PUT", &one, Some(draft)).await;
    assert_eq!((status, again["revision"].clone()), (200, json!(1)));
    let (status, read) = world.call("GET", &one, None).await;
    assert_eq!(status, 200);
    assert_eq!(read["document"]["fields"]["name"]["value"], "Leaking tap");
    let (_, listed) = world.call("GET", &world.path("/drafts"), None).await;
    assert_eq!(listed["data"].as_array().map(Vec::len), Some(1));
    let (status, swept) = world.call("POST", &world.path("/drafts/sweep"), None).await;
    assert_eq!((status, swept["expired"].clone()), (200, json!(0)));
    let (status, notices) = world
        .call("GET", &world.path("/drafts/notices"), None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(
        notices,
        json!({"expired": 0, "dropped": 0, "kept": 0, "returned": 0, "unrestored": 0})
    );
    let (status, _) = world.call("DELETE", &one, None).await;
    assert_eq!(status, 204);
    let (status, _) = world.call("GET", &one, None).await;
    assert_eq!(status, 404);
}

/// A standalone workspace has one member and no server: nothing is ever
/// sent, so nothing is ever handed back (ADR 0024 §3). A field its owner
/// makes read-only keeps the value they gave it, with no draft and no
/// notice, and takes no further change.
#[tokio::test]
async fn a_field_made_read_only_keeps_its_value_in_a_standalone_workspace() {
    let world = World::new();
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "ticket", "label": "Ticket", "plural_label": "Tickets"})),
        )
        .await;
    let field = world
        .ok(
            "POST",
            "/objects/custom:ticket/fields",
            Some(json!({"name": "grade", "label": "Grade", "field_type": "text"})),
        )
        .await;
    let created = world
        .ok(
            "POST",
            "/objects/custom:ticket/records",
            Some(json!({"name": "Printer jam", "custom:grade": "silver"})),
        )
        .await;
    let id = created["id"].as_str().expect("id").to_owned();
    let one = format!("/objects/custom:ticket/records/{id}");
    world
        .ok(
            "PATCH",
            &one,
            Some(json!({"expected_version": created["version"], "custom:grade": "gold"})),
        )
        .await;
    world
        .ok(
            "PATCH",
            "/objects/custom:ticket/fields/custom:grade",
            Some(json!({"expected_version": field["version"], "read_only": true})),
        )
        .await;

    let record = world.ok("GET", &one, None).await;
    assert_eq!(record["custom:grade"], json!("gold"), "{record}");
    let (status, refused) = world
        .call(
            "PATCH",
            &world.path(&one),
            Some(json!({"expected_version": record["version"], "custom:grade": "platinum"})),
        )
        .await;
    assert_eq!(status, 403, "{refused}");
    let (_, listed) = world.call("GET", &world.path("/drafts"), None).await;
    assert_eq!(listed["data"], json!([]), "{listed}");
    let (_, notices) = world
        .call("GET", &world.path("/drafts/notices"), None)
        .await;
    assert_eq!(
        notices,
        json!({"expired": 0, "dropped": 0, "kept": 0, "returned": 0, "unrestored": 0})
    );
    world.finish().await;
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
    // No plugin is enabled, so no app is offered (ADR 0041 §6).
    assert_eq!(ui["apps"], json!([]), "{ui}");
    // The built-in theme is the default; no carried plugin offers a theme
    // yet (ADR 0047 §8).
    assert_eq!(
        ui["themes"],
        json!({"default": "original", "offered": []}),
        "{ui}"
    );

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

/// The query text as a URL query value: everything but unreserved
/// characters percent-encoded.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// The names a calendar query returns, in order.
fn calendar_names(result: &Value) -> Vec<String> {
    result["data"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["name"].as_str().map(str::to_owned))
        .collect()
}

/// The web calendar (#357) in a local workspace: it reads only the shown
/// days through the record query language, moves an entry with an
/// ordinary update and creates one with its date, all through the bridge.
#[tokio::test]
async fn a_calendar_reads_moves_and_creates_records_in_a_local_workspace() {
    let world = World::new();
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "visit", "label": "Visit", "plural_label": "Visits"})),
        )
        .await;
    for (name, label, field_type) in [
        ("starts_at", "Starts at", "date_time"),
        ("report_due", "Report due", "date"),
    ] {
        world
            .ok(
                "POST",
                "/objects/custom:visit/fields",
                Some(json!({"name": name, "label": label, "field_type": field_type, "indexed": true})),
            )
            .await;
    }
    world
        .ok(
            "POST",
            "/objects/custom:visit/validation-rules",
            Some(json!({
                "name": "due_this_year", "condition": "YEAR(custom:report_due) = 2027",
                "message": "Reports are due this year", "error_field": "custom:report_due",
            })),
        )
        .await;
    let mut ids = Vec::new();
    for (name, starts, due) in [
        ("Boiler service", "2026-12-09T08:30:00Z", "2026-12-10"),
        ("O'Brien leak", "2026-12-12T23:30:00Z", "2026-12-31"),
        ("Next week", "2026-12-14T09:00:00Z", "2026-12-21"),
    ] {
        let created = world
            .ok(
                "POST",
                "/objects/custom:visit/records",
                Some(json!({"name": name, "custom:starts_at": starts, "custom:report_due": due})),
            )
            .await;
        ids.push(created["id"].as_str().expect("id").to_owned());
    }

    // The week of 7 December in Paris: local midnights as UTC instants.
    let week = |extra: &str| {
        format!(
            "SELECT name, version, custom:starts_at AS calendar_value FROM custom:visit \
             WHERE custom:starts_at >= 2026-12-06T23:00:00.000Z AND custom:starts_at < 2026-12-13T23:00:00.000Z{extra} \
             ORDER BY custom:starts_at ASC"
        )
    };
    let result = world
        .ok(
            "GET",
            &format!("/query?q={}&page_size=200", encode(&week(""))),
            None,
        )
        .await;
    assert_eq!(
        calendar_names(&result),
        ["Boiler service", "O'Brien leak"],
        "{result}"
    );
    let row = &result["data"][0];
    assert_eq!(row["id"], json!(ids[0]), "{result}");
    assert_eq!(row["version"], json!(1), "{result}");
    assert_eq!(
        row["calendar_value"], "2026-12-09T08:30:00.000000Z",
        "{result}"
    );
    // The search, as the calendar escapes it.
    let searched = world
        .ok(
            "GET",
            &format!("/query?q={}", encode(&week(" AND name LIKE '%o\\'brien%'"))),
            None,
        )
        .await;
    assert_eq!(calendar_names(&searched), ["O'Brien leak"], "{searched}");

    // A date field's month, whole weeks from Monday: dates as dates.
    let month = "SELECT name, version, custom:report_due AS calendar_value FROM custom:visit \
                 WHERE custom:report_due >= 2026-11-30 AND custom:report_due < 2027-01-04 \
                 ORDER BY custom:report_due ASC";
    let result = world
        .ok("GET", &format!("/query?q={}", encode(month)), None)
        .await;
    assert_eq!(
        calendar_names(&result),
        ["Boiler service", "Next week", "O'Brien leak"],
        "{result}"
    );
    assert_eq!(
        result["data"][2]["calendar_value"], "2026-12-31",
        "{result}"
    );

    // A move is an update with the version: a rule refuses it, and a
    // stale version conflicts.
    let path = format!("/objects/custom:visit/records/{}", ids[1]);
    let (status, refused) = world
        .call(
            "PATCH",
            &world.path(&path),
            Some(json!({"expected_version": 1, "custom:report_due": "2027-01-01"})),
        )
        .await;
    assert_eq!(status, 400, "{refused}");
    assert!(
        refused.to_string().contains("Reports are due this year"),
        "{refused}"
    );
    let moved = world
        .ok(
            "PATCH",
            &path,
            Some(json!({"expected_version": 1, "custom:starts_at": "2026-12-15T23:30:00.000Z"})),
        )
        .await;
    assert_eq!(moved["version"], json!(2), "{moved}");
    let (status, _) = world
        .call(
            "PATCH",
            &world.path(&path),
            Some(json!({"expected_version": 1, "custom:starts_at": "2026-12-16T09:00:00.000Z"})),
        )
        .await;
    assert_eq!(status, 409);
    let result = world
        .ok("GET", &format!("/query?q={}", encode(&week(""))), None)
        .await;
    assert_eq!(calendar_names(&result), ["Boiler service"], "{result}");

    // New from a slot: the record starts with the slot's date.
    world
        .ok(
            "POST",
            "/objects/custom:visit/records",
            Some(json!({"name": "Fitted from the calendar", "custom:starts_at": "2026-12-11T08:00:00.000Z"})),
        )
        .await;
    let result = world
        .ok("GET", &format!("/query?q={}", encode(&week(""))), None)
        .await;
    assert_eq!(
        calendar_names(&result),
        ["Boiler service", "Fitted from the calendar"],
        "{result}"
    );
    world.finish().await;
}

/// Every route the bridge serves, with whether a standalone workspace
/// serves it. `{o}` is an object, `{r}` a record and `_` any other segment.
const ROUTES: &[(&str, &str, bool)] = &[
    ("GET", "/api/v1/workspaces/:workspace_id/recycle-bin", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/recycle-bin/records",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/recycle-bin/types",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/recycle-bin/told",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/recycle-bin/delete",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/recycle-bin/delete/preview",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/recycle-bin/empty",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/recycle-bin/empty",
        true,
    ),
    ("GET", "/api/v1/me", true),
    ("GET", "/api/v1/workspaces", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/ui/contributions",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/dashboard-cards/:card_id",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/call",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/layout",
        true,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/layout",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/layout",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/widgets",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/widgets",
        true,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/widgets/:widget_id",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/apps/:app_id/widgets/:widget_id",
        true,
    ),
    ("POST", "/api/v1/workspaces/:workspace_id/ui/route", false),
    ("GET", "/api/v1/workspaces/:workspace_id/users", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/users/:user_id",
        true,
    ),
    ("GET", "/api/v1/workspaces/:workspace_id/roles", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/me/appearance",
        false,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/me/appearance",
        false,
    ),
    ("GET", "/api/v1/workspaces/:workspace_id/objects", true),
    ("POST", "/api/v1/workspaces/:workspace_id/objects", true),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/draft-settings",
        true,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/objects/draft-settings",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/workspace-settings",
        true,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/objects/workspace-settings",
        true,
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
        "/api/v1/workspaces/:workspace_id/objects/:object/fields/:field/delete/preview",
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
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions",
        true,
    ),
    (
        "PATCH",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions/:action",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/quick-actions/:action",
        true,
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
    ("POST", "/api/v1/workspaces/:workspace_id/composite", true),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/sync/revocations",
        false,
    ),
    ("GET", "/api/v1/workspaces/:workspace_id/sync/pins", false),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/before-save-automations",
        false,
    ),
    // A standalone workspace never syncs, so holds no conflicts.
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/sync/conflicts",
        false,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/sync/conflicts/:object/:record_id/settle",
        false,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/sync/conflicts/:object/:record_id",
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
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field/changes",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field/removed",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field/removed/:file",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field/removed/:file",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field/removed/:file/restore",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/files/:field/:file",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/undelete",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/quick-actions/:action",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/quick-actions/:action/message",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/objects/:object/action-messages",
        true,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/objects/:object/action-messages/:action",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/action-messages/:action/preview",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/archive",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/unarchive",
        true,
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
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/fields/:field/check",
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
    // Drafts are the member's own, kept in the file (ADR 0036 §10).
    ("GET", "/api/v1/workspaces/:workspace_id/drafts", true),
    ("DELETE", "/api/v1/workspaces/:workspace_id/drafts", true),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/drafts/sweep",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/drafts/notices",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/drafts/notices",
        true,
    ),
    (
        "GET",
        "/api/v1/workspaces/:workspace_id/drafts/:draft_id",
        true,
    ),
    (
        "PUT",
        "/api/v1/workspaces/:workspace_id/drafts/:draft_id",
        true,
    ),
    (
        "DELETE",
        "/api/v1/workspaces/:workspace_id/drafts/:draft_id",
        true,
    ),
    (
        "POST",
        "/api/v1/workspaces/:workspace_id/objects/:object/records/:record/device-contacts-exports",
        true,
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

/// The owner arranges an app's Today for themselves (ADR 0048 §10, slice
/// 1): the arrangement is kept in the workspace's file, read back as kept,
/// and reset to the app's own.
#[tokio::test]
async fn the_owner_keeps_an_arrangement_of_today_in_the_workspace() {
    let world = World::new();
    let app = "/apps/platform.fieldservice:jobs/layout";
    let none = world.ok("GET", app, None).await;
    assert_eq!(none["arranged"], false, "{none}");
    let kept = world
        .ok(
            "PUT",
            app,
            Some(json!({
                "widgets": [
                    {"id": "platform.fieldservice:done_today", "size": "small"},
                    {"id": "platform.fieldservice:todays_visits", "size": "large"},
                ],
                "hidden": ["platform.fieldservice:unscheduled_jobs"],
            })),
        )
        .await;
    assert_eq!(kept["arranged"], true, "{kept}");
    let read = world.ok("GET", app, None).await;
    assert_eq!(read["widgets"][1]["size"], "large", "{read}");
    assert_eq!(
        read["hidden"],
        json!(["platform.fieldservice:unscheduled_jobs"])
    );
    // A size the platform does not know is refused as the wrong shape.
    let (status, body) = world
        .call(
            "PUT",
            &world.path(app),
            Some(json!({"widgets": [{"id": "x", "size": "huge"}], "hidden": []})),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    // An app the carried plugins do not declare is missing.
    let (status, _) = world
        .call("GET", &world.path("/apps/elsewhere:app/layout"), None)
        .await;
    assert_eq!(status, 404);
    let (status, _) = world.call("DELETE", &world.path(app), None).await;
    assert_eq!(status, 204);
    let reset = world.ok("GET", app, None).await;
    assert_eq!(reset["arranged"], false, "{reset}");
    world.finish().await;
}

/// The owner makes widgets of their own on an app's Today (ADR 0048 §10,
/// slice 1): kept in the workspace's file, answered as the owner, changed
/// and deleted.
#[tokio::test]
async fn the_owner_makes_widgets_of_their_own_on_today() {
    let world = World::new();
    // Any object the owner can read, their own included.
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "job", "label": "Job", "plural_label": "Jobs"})),
        )
        .await;
    let widgets = "/apps/platform.fieldservice:jobs/widgets";
    let none = world.ok("GET", widgets, None).await;
    assert_eq!(none["widgets"], json!([]), "{none}");
    let made = world
        .call(
            "POST",
            &world.path(widgets),
            Some(json!({
                "kind": "count",
                "label": "Every job",
                "query": "SELECT COUNT() FROM custom:job",
            })),
        )
        .await;
    assert_eq!(made.0, 201, "{}", made.1);
    let id = made.1["id"].as_str().expect("id").to_owned();
    // Listed as the owner's, and answered as them. (This workspace has
    // none of the app's own objects, so the app is not offered here; the
    // engine's conformance suite checks the widget joins the app's cards.)
    let listed = world.ok("GET", widgets, None).await;
    assert_eq!(listed["widgets"][0]["id"], id, "{listed}");
    assert_eq!(listed["widgets"][0]["label"], "Every job", "{listed}");
    let answer = world
        .ok("GET", &format!("/dashboard-cards/@widget:{id}"), None)
        .await;
    assert_eq!(answer["personal"], true, "{answer}");
    assert_eq!(answer["count"], 0, "{answer}");
    // A query its presentation cannot show is refused.
    let (status, body) = world
        .call(
            "POST",
            &world.path(widgets),
            Some(json!({
                "kind": "count",
                "label": "Names",
                "query": "SELECT name FROM custom:job",
            })),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(
        body["errors"][0]["code"], "dashboards.widget_unusable",
        "{body}"
    );
    let changed = world
        .ok(
            "PUT",
            &format!("{widgets}/{id}"),
            Some(json!({
                "kind": "list",
                "label": "Jobs",
                "query": "SELECT name FROM custom:job ORDER BY name",
            })),
        )
        .await;
    assert_eq!(changed["kind"], "list", "{changed}");
    let (status, _) = world
        .call("DELETE", &world.path(&format!("{widgets}/{id}")), None)
        .await;
    assert_eq!(status, 204);
    let (status, _) = world
        .call("GET", &world.path("/apps/elsewhere:app/widgets"), None)
        .await;
    assert_eq!(status, 404);
    world.finish().await;
}

/// A form checks what the owner types before saving it: a phone number
/// comes back international with its kind and country, and a value the
/// field does not take answers the issue a save would raise.
#[tokio::test]
async fn the_owner_checks_a_typed_value_before_saving_it() {
    let world = World::new();
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "client", "label": "Client", "plural_label": "Clients"})),
        )
        .await;
    world
        .ok(
            "POST",
            "/objects/custom:client/fields",
            Some(json!({"name": "phone", "label": "Phone", "field_type": "phone"})),
        )
        .await;
    let check = world.path("/objects/custom:client/fields/custom:phone/check");
    let checked = world
        .ok(
            "POST",
            "/objects/custom:client/fields/custom:phone/check",
            Some(json!({"value": "+351 912 345 678"})),
        )
        .await;
    assert_eq!(
        checked,
        json!({"value": "+351 912 345 678", "phone": {"kind": "mobile", "country": "PT"}})
    );
    // A new workspace's time zone names no country, so a number needs
    // its code.
    for (typed, code) in [
        ("912 345 678", "records.phone_country_code_needed"),
        ("+351 123", "records.phone_invalid"),
    ] {
        let (status, refused) = world
            .call("POST", &check, Some(json!({"value": typed})))
            .await;
        assert_eq!(status, 400, "{typed}: {refused}");
        assert_eq!(refused["code"], "validation.failed");
        assert_eq!(refused["errors"][0]["field"], "custom:phone");
        assert_eq!(refused["errors"][0]["code"], code, "{typed}");
    }
    // The body holds the value and nothing else; an unknown field is
    // refused as a save refuses it.
    let (status, refused) = world
        .call("POST", &check, Some(json!({"value": "1", "other": 2})))
        .await;
    assert_eq!(
        (status, refused["errors"][0]["code"].clone()),
        (400, json!("request.invalid"))
    );
    let (status, refused) = world
        .call(
            "POST",
            &world.path("/objects/custom:client/fields/custom:nothing/check"),
            Some(json!({"value": "1"})),
        )
        .await;
    assert_eq!(
        (status, refused["errors"][0]["code"].clone()),
        (400, json!("records.field_unknown"))
    );
    // Nothing was saved.
    let records = world
        .ok("GET", "/objects/custom:client/records", None)
        .await;
    assert_eq!(records["data"], json!([]), "{records}");
    world.finish().await;
}

/// The owner's user record, which `created_by` and `owner` link to, is
/// served from the workspace itself; anyone else is missing.
#[tokio::test]
async fn the_owner_has_a_user_record() {
    let world = World::new();
    let user = world
        .ok("GET", &format!("/users/{}", world.owner), None)
        .await;
    assert_eq!(
        user,
        json!({
            "id": world.owner,
            "name": "Ada Lovelace",
            "email": null,
            "roles": ["Owner"],
            "manager": null,
        })
    );
    for id in [Uuid::now_v7().to_string(), "not-an-id".to_owned()] {
        let (status, body) = world
            .call("GET", &world.path(&format!("/users/{id}")), None)
            .await;
        assert_eq!(status, 404, "{id}: {body}");
        assert_eq!(body["code"], "resource.unavailable", "{id}: {body}");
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

/// The audit entries of saves to the phone's Contacts in the workspace's
/// own trail, as `(target, actor, metadata)`.
async fn contacts_exports_audited(world: &World) -> Vec<(String, String, Value)> {
    let pool = world.files.pool(world.workspace).await.expect("pool");
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT target, actor_id, metadata FROM audit_log \
         WHERE action = 'records.record.exported_to_device_contacts'",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    rows.into_iter()
        .map(|(target, actor, metadata)| {
            (
                target,
                actor,
                serde_json::from_str(&metadata).expect("metadata"),
            )
        })
        .collect()
}

/// Add to Contacts in a phone-only workspace (ADR 0052 §4) behaves as with
/// a server: refused while the owner has not allowed it; once allowed, a
/// save is audited in the workspace's own trail, once per save id, naming
/// the record and never a value.
#[tokio::test]
async fn a_save_to_contacts_is_audited_in_the_workspace_itself() {
    let world = World::new();
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "customer", "label": "Customer", "plural_label": "Customers"})),
        )
        .await;
    world
        .ok(
            "POST",
            "/objects/custom:customer/fields",
            Some(json!({"name": "phone", "label": "Phone", "field_type": "phone"})),
        )
        .await;
    let ana = world
        .ok(
            "POST",
            "/objects/custom:customer/records",
            Some(json!({"name": "Ana Silva", "custom:phone": "+351912345678"})),
        )
        .await;
    let id = ana["id"].as_str().expect("id");
    let exports = format!("/objects/custom:customer/records/{id}/device-contacts-exports");
    let save = Uuid::now_v7();

    // Off by default: refused, nothing recorded.
    let (status, refused) = world
        .call("POST", &world.path(&exports), Some(json!({"id": save})))
        .await;
    assert_eq!(
        (status, refused["code"].clone()),
        (403, json!("device_exports.off"))
    );
    assert!(contacts_exports_audited(&world).await.is_empty());

    // The owner allows it in the workspace's settings.
    let settings = world.ok("GET", "/objects/workspace-settings", None).await;
    world
        .ok(
            "PUT",
            "/objects/workspace-settings",
            Some(json!({"contacts_export_ios": true, "expected_version": settings["version"]})),
        )
        .await;

    // Done: audited once, even sent twice.
    for _ in 0..2 {
        let (status, body) = world
            .call("POST", &world.path(&exports), Some(json!({"id": save})))
            .await;
        assert_eq!(status, 204, "{body}");
    }
    let audited = contacts_exports_audited(&world).await;
    assert_eq!(audited.len(), 1, "{audited:?}");
    assert_eq!(audited[0].0, format!("record:{id}"));
    assert_eq!(audited[0].1, world.owner.to_string());
    let text = audited[0].2.to_string();
    assert!(
        !text.contains("Ana") && !text.contains("912345678"),
        "no values: {text}"
    );
    assert_eq!(audited[0].2["export_id"], json!(save));
    world.finish().await;
}

/// Quick actions on a phone with no server (ADR 0041): the list a record's
/// buttons come from is the engine's own, as on a server, and the owner,
/// who holds `objects.manage`, makes, changes and removes them too.
#[tokio::test]
async fn the_owner_lists_and_defines_quick_actions() {
    let world = World::new();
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
            "/objects/custom:ticket/fields",
            Some(json!({"name": "urgent", "label": "Urgent", "field_type": "boolean"})),
        )
        .await;
    let path = "/objects/custom:ticket/quick-actions";
    assert_eq!(world.ok("GET", path, None).await["data"], json!([]));
    let made = world
        .ok(
            "POST",
            path,
            Some(json!({
                "name": "escalate",
                "label": "Escalate",
                "kind": "update",
                "fields": [],
                "presets": {"custom:urgent": true},
            })),
        )
        .await;
    let listed = world.ok("GET", path, None).await;
    assert_eq!(listed["data"][0]["name"], "escalate", "{listed}");
    let record = world
        .ok(
            "POST",
            "/objects/custom:ticket/records",
            Some(json!({"name": "Leaking tap"})),
        )
        .await;
    let ran = world
        .ok(
            "POST",
            &format!(
                "/objects/custom:ticket/records/{}/quick-actions/escalate",
                record["id"].as_str().expect("id")
            ),
            Some(json!({"expected_version": 1, "values": {}})),
        )
        .await;
    assert_eq!(ran["custom:urgent"], true, "{ran}");
    let one = format!("{path}/escalate");
    let changed = world
        .ok(
            "PATCH",
            &one,
            Some(json!({"label": "Make urgent", "expected_version": made["version"]})),
        )
        .await;
    assert_eq!(changed["label"], "Make urgent", "{changed}");
    let (status, removed) = world
        .call(
            "DELETE",
            &world.path(&format!("{one}?expected_version={}", changed["version"])),
            None,
        )
        .await;
    assert!((200..300).contains(&status), "{removed}");
    assert_eq!(world.ok("GET", path, None).await["data"], json!([]));
    // An object the workspace does not have lists nothing, as on a server.
    let (status, _) = world
        .call(
            "GET",
            &world.path("/objects/custom:nothing/quick-actions"),
            None,
        )
        .await;
    assert_eq!(status, 404);
    world.finish().await;
}

/// Archiving (ADR 0035 G1) on a phone with no server is the server's own:
/// the record leaves the everyday list, stays readable, and comes back.
#[tokio::test]
async fn the_owner_archives_a_record_and_brings_it_back() {
    let world = World::new();
    world
        .ok(
            "POST",
            "/objects",
            Some(json!({"name": "ticket", "label": "Ticket", "plural_label": "Tickets"})),
        )
        .await;
    let records = "/objects/custom:ticket/records";
    let record = world
        .ok("POST", records, Some(json!({"name": "Leaking tap"})))
        .await;
    let one = format!("{records}/{}", record["id"].as_str().expect("id"));
    let archived = world
        .ok("POST", &format!("{one}/archive?expected_version=1"), None)
        .await;
    assert!(archived["archived_at"].is_string(), "{archived}");
    assert_eq!(world.ok("GET", records, None).await["data"], json!([]));
    let kept = world
        .ok("GET", &format!("{records}?status=archived"), None)
        .await;
    assert_eq!(kept["data"][0]["id"], record["id"], "{kept}");
    let (status, again) = world
        .call(
            "POST",
            &world.path(&format!("{one}/archive?expected_version=2")),
            None,
        )
        .await;
    assert_eq!(
        (status, again["code"].clone()),
        (409, json!("records.already_archived"))
    );
    let back = world
        .ok("POST", &format!("{one}/unarchive?expected_version=2"), None)
        .await;
    assert_eq!(back["archived_at"], Value::Null, "{back}");
    world.finish().await;
}

/// The Record drafts settings (ADR 0036 §10) are the workspace's own on a
/// phone with no server, which keeps its drafts itself.
#[tokio::test]
async fn the_owner_reads_and_changes_the_draft_settings() {
    let world = World::new();
    let path = "/objects/draft-settings";
    let before = world.ok("GET", path, None).await;
    let after = world
        .ok(
            "PUT",
            path,
            Some(json!({"expiry_days": 7, "expected_version": before["version"]})),
        )
        .await;
    assert_eq!(after["expiry_days"], 7, "{after}");
    let (_, ui) = world
        .call("GET", &world.path("/ui/contributions"), None)
        .await;
    assert_eq!(ui["drafts"]["expiry_days"], 7, "{ui}");
    world.finish().await;
}
