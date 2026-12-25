//! Names in the member's language on the phone (ADR 0042 §4): a phone-only
//! workspace gives every label in the language of each request, with no
//! server and nothing kept between two languages; a workspace made by an
//! app from before translations has them once it opens again; and a synced
//! replica takes those its app carries.

use platform_device::{device_databases, Bridge, DeviceHost, LocalOwner, MemoryKeys, Workspace};
use platform_objects::replica_definitions::RemoteObject;
use platform_objects::store::sqlite::SqliteObjectStore;
use platform_objects::{AccessFlags, ObjectCaller, ObjectService, ObjectStore};
use plugin_contract::languages::Language;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

struct World {
    _directory: tempfile::TempDir,
    files: Arc<platform_storage::sqlite::SqliteTenantDatabases>,
    store: Arc<dyn ObjectStore>,
    workspace: Uuid,
    owner: Uuid,
    bridge: Bridge,
}

impl World {
    /// The phone's own workspace, with every plugin the app carries.
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let files = device_databases(directory.path(), Arc::new(MemoryKeys::new()));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
        let (workspace, owner) = (Uuid::now_v7(), Uuid::now_v7());
        let host = DeviceHost::standalone(
            store.clone(),
            workspace,
            LocalOwner {
                user_id: owner,
                display_name: "Ana Costa".into(),
                role_id: Uuid::now_v7(),
            },
            Workspace {
                name: "Canalizações Costa".into(),
            },
        );
        let enabled: Vec<(String, bool)> = platform_device::plugins::bundled_ids()
            .into_iter()
            .map(|id| (id, true))
            .collect();
        platform_device::plugins::set(&store, workspace, owner, &enabled, &mut Vec::new())
            .await
            .expect("enabled")
            .expect("carried");
        Self {
            _directory: directory,
            files,
            store,
            workspace,
            owner,
            bridge: Bridge::new(host),
        }
    }

    async fn answer(
        &self,
        method: &str,
        rest: &str,
        language: Option<&str>,
        body: Option<Value>,
    ) -> http::Response<Vec<u8>> {
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("/api/v1/workspaces/{}{rest}", self.workspace));
        if let Some(language) = language {
            request = request.header("accept-language", language);
        }
        let bytes = body.map_or_else(Vec::new, |body| serde_json::to_vec(&body).expect("body"));
        if !bytes.is_empty() {
            request = request.header("content-type", "application/json");
        }
        let response = self
            .bridge
            .handle(request.body(bytes).expect("request"))
            .await;
        let (parts, body) = response.into_parts();
        http::Response::from_parts(parts, body.to_vec())
    }

    async fn get(&self, rest: &str, language: &str) -> Value {
        let response = self.answer("GET", rest, Some(language), None).await;
        assert_eq!(response.status(), 200, "{rest}");
        serde_json::from_slice(response.body()).expect("json")
    }
}

fn label_of<'a>(list: &'a Value, key: &str, id: &str) -> &'a str {
    list.as_array()
        .expect("a list")
        .iter()
        .find(|item| item[key] == id)
        .unwrap_or_else(|| panic!("no {id} in {list}"))["label"]
        .as_str()
        .expect("label")
}

#[tokio::test]
async fn a_phone_only_workspace_names_everything_in_the_language_asked() {
    let world = World::new().await;
    let pt = world.get("/ui/contributions", "pt-PT,pt;q=0.9").await;
    let en = world.get("/ui/contributions", "en").await;
    assert_ne!(pt["revision"], en["revision"]);
    let jobs = "platform.fieldservice:jobs";
    assert_eq!(label_of(&pt["apps"], "id", jobs), "Trabalhos");
    assert_eq!(label_of(&en["apps"], "id", jobs), "Jobs");
    let request = "platform.fieldservice:new_request";
    assert_eq!(
        label_of(&pt["guided_creates"], "id", request),
        "Novo pedido"
    );
    // The device lists people in its navigation itself.
    let people = "objects.platform.contacts:person";
    assert_eq!(label_of(&pt["navigation"], "id", people), "Pessoas");

    let path = "/objects/platform.fieldservice:visit";
    let visit = world.get(path, "pt-PT").await;
    assert_eq!(visit["api_name"], "platform.fieldservice:visit");
    assert_eq!(visit["label"], "Visita");
    assert_eq!(world.get(path, "en").await["label"], "Visit");
    assert_eq!(world.get(path, "pt-BR").await["label"], "Visita");

    let answer = world.answer("GET", path, Some("pt-PT"), None).await;
    assert_eq!(answer.headers()["content-language"], "pt-PT");
    assert_eq!(answer.headers()["vary"], "accept-language");
    let nonsense = "x".repeat(10_000);
    for asked in [None, Some("fr"), Some("pt_PT;;;"), Some(nonsense.as_str())] {
        let answer = world.answer("GET", path, asked, None).await;
        assert_eq!(answer.headers()["content-language"], "en");
        let visit: Value = serde_json::from_slice(answer.body()).expect("json");
        assert_eq!(visit["label"], "Visit");
    }

    // A rule's message is the plugin's own in that language.
    let job = world
        .answer(
            "POST",
            "/objects/platform.fieldservice:job/records",
            None,
            Some(json!({"name": "Fuga"})),
        )
        .await;
    let job: Value = serde_json::from_slice(job.body()).expect("json");
    let backwards = json!({
        "name": "Reparar", "platform.fieldservice:job": job["id"],
        "platform.fieldservice:scheduled_start": "2026-12-20T10:00:00Z",
        "platform.fieldservice:scheduled_end": "2026-12-20T09:00:00Z",
    });
    let refused = world
        .answer(
            "POST",
            "/objects/platform.fieldservice:visit/records",
            Some("pt-PT"),
            Some(backwards),
        )
        .await;
    assert_eq!(refused.status(), 400);
    let refused = String::from_utf8(refused.body().clone()).expect("text");
    assert!(
        refused.contains("O fim agendado tem de ser depois do início agendado."),
        "{refused}"
    );

    // The notice of what leaves the recycle bin names the bins.
    let leads = "/objects/platform.sales:lead/records";
    let lead = world
        .answer("POST", leads, None, Some(json!({"name": "Inês Alves"})))
        .await;
    assert_eq!(lead.status(), 201);
    let lead: Value = serde_json::from_slice(lead.body()).expect("json");
    let path = format!(
        "{leads}/{}?expected_version={}",
        lead["id"].as_str().expect("id"),
        lead["version"]
    );
    let deleted = world.answer("DELETE", &path, None, None).await;
    assert_eq!(deleted.status(), 200);
    let bins = world.get("/recycle-bin", "pt-PT").await;
    assert_eq!(bins["bins"][0]["plural_label"], "Potenciais clientes");
    let bins = world.get("/recycle-bin", "en").await;
    assert_eq!(bins["bins"][0]["plural_label"], "Leads");

    // A draft kept in one language is given back in the one asked.
    let draft = Uuid::now_v7();
    let saved = world
        .answer(
            "PUT",
            &format!("/drafts/{draft}"),
            Some("en"),
            Some(json!({
                "key": "[\"create\",\"platform.fieldservice:visit\",1]",
                "kind": "create", "object": "platform.fieldservice:visit",
                "document": {"format": 1, "objectLabel": "Visit", "fields": {}},
                "expected_revision": 0, "writer": "tab-1",
            })),
        )
        .await;
    assert_eq!(saved.status(), 200);
    let drafts = world.get("/drafts", "pt-PT").await;
    assert_eq!(drafts["data"][0]["document"]["objectLabel"], "Visita");
    world.files.close_all().await;
}

/// The update path of every phone already in use: the workspace has this
/// version's objects and no translations, and the app that opens it carries
/// the same plugin versions with them.
#[tokio::test]
async fn a_workspace_from_before_translations_has_them_once_it_opens() {
    let world = World::new().await;
    let pool = world.files.pool(world.workspace).await.expect("pool");
    sqlx::query("DELETE FROM metadata_translations")
        .execute(&pool)
        .await
        .expect("as an earlier app left it");
    let path = "/objects/platform.fieldservice:job";
    assert_eq!(world.get(path, "pt-PT").await["label"], "Job");
    platform_device::plugins::upgrade(&world.store, world.workspace, world.owner)
        .await
        .expect("opened");
    assert_eq!(world.get(path, "pt-PT").await["label"], "Trabalho");
    // Opening it again writes nothing.
    let changes = "SELECT count(*) FROM audit_log";
    let before: i64 = sqlx::query_scalar(changes)
        .fetch_one(&pool)
        .await
        .expect("count");
    platform_device::plugins::upgrade(&world.store, world.workspace, world.owner)
        .await
        .expect("opened again");
    let after: i64 = sqlx::query_scalar(changes)
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(before, after);
    drop(pool);
    world.files.close_all().await;
}

#[tokio::test]
async fn a_synced_replica_names_what_the_server_describes_from_what_the_app_carries() {
    let server = World::new().await;
    let office = ObjectService::new(
        server.store.clone(),
        ObjectCaller::new(
            server.workspace,
            server.owner,
            [platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
            vec![],
        ),
    );
    let directory = tempfile::tempdir().expect("dir");
    let files = device_databases(directory.path(), Arc::new(MemoryKeys::new()));
    let replica = ObjectService::new(
        Arc::new(SqliteObjectStore::new(files.clone())),
        ObjectCaller::new(
            server.workspace,
            server.owner,
            Default::default(),
            vec![Uuid::now_v7()],
        ),
    )
    .with_replica();
    // The server describes jobs only, and has since renamed one field.
    let (mut job, _) = office
        .describe("platform.fieldservice:job")
        .await
        .expect("job");
    let access = AccessFlags {
        read: true,
        ..AccessFlags::default()
    };
    for field in &mut job.fields {
        if field.api_name == "platform.fieldservice:status" {
            field.label = "Progress".into();
        }
    }
    replica
        .apply_remote_definitions(&[RemoteObject::from_definition(&job, access, None)])
        .await
        .expect("applied");
    let manifests: Vec<Manifest> = [(
        include_str!("../../../plugins/field-service/plugin.toml"),
        include_str!("../../../plugins/field-service/locales/pt.toml"),
    )]
    .into_iter()
    .map(|(toml, pt)| Manifest::parse_package(toml, [("pt", pt)]).expect("a package"))
    .collect();
    replica
        .put_carried_translations(&manifests)
        .await
        .expect("taken");
    assert!(office.put_carried_translations(&manifests).await.is_err());

    let member = replica.clone().speaking(Language::exact("pt-PT"));
    let named: Vec<String> = member
        .list_objects()
        .await
        .expect("objects")
        .into_iter()
        .map(|(object, _)| object.label)
        .collect();
    assert_eq!(named, ["Trabalho"], "nothing the server did not describe");
    let (job, _) = member
        .describe("platform.fieldservice:job")
        .await
        .expect("job");
    let status = job.field("platform.fieldservice:status").expect("status");
    assert_eq!(status.label, "Progress", "the server's newer label");
    let (job, _) = replica
        .describe("platform.fieldservice:job")
        .await
        .expect("job");
    assert_eq!(job.label, "Job");
    files.close_all().await;
    server.files.close_all().await;
}

/// A draft's labels are replaced only from definitions its member reads now.
#[tokio::test]
async fn a_draft_is_relabelled_only_from_what_the_member_reads() {
    const HIDDEN: &str = "platform.sales:email";
    let world = World::new().await;
    let role = Uuid::now_v7();
    let engine = |permissions: &[&str]| {
        ObjectService::new(
            world.store.clone(),
            ObjectCaller::new(
                world.workspace,
                world.owner,
                permissions.iter().map(|name| (*name).to_owned()).collect(),
                vec![role],
            ),
        )
    };
    // The office restricted the field.
    let pool = world.files.pool(world.workspace).await.expect("pool");
    let restricted = sqlx::query(
        "UPDATE field_definitions SET read_permission = 'leads.email.read' WHERE api_name = ?1",
    )
    .bind(HIDDEN)
    .execute(&pool)
    .await
    .expect("restricted");
    assert_eq!(restricted.rows_affected(), 1);
    drop(pool);
    let draft = Uuid::now_v7();
    let saved = world
        .answer(
            "PUT",
            &format!("/drafts/{draft}"),
            Some("en"),
            Some(json!({
                "key": "[\"create\",\"platform.fieldservice:visit\",1]",
                "kind": "create", "object": "platform.fieldservice:visit",
                "document": {"format": 1, "objectLabel": "Visit", "fields": {}},
                "expected_revision": 0, "writer": "tab-1",
            })),
        )
        .await;
    assert_eq!(saved.status(), 200);
    let drafts = world.get("/drafts", "pt-PT").await;
    assert_eq!(drafts["data"][0]["document"]["objectLabel"], "Visita");
    world.files.close_all().await;
}

/// The update path of every phone already in use: the workspace has this
/// version's objects and no translations, and the app that opens it carries
/// the same plugin versions with them.
#[tokio::test]
async fn a_workspace_from_before_translations_has_them_once_it_opens() {
    let world = World::new().await;
    let pool = world.files.pool(world.workspace).await.expect("pool");
    sqlx::query("DELETE FROM metadata_translations")
        .execute(&pool)
        .await
        .expect("as an earlier app left it");
    let path = "/objects/platform.fieldservice:job";
    assert_eq!(world.get(path, "pt-PT").await["label"], "Job");
    platform_device::plugins::upgrade(&world.store, world.workspace, world.owner)
        .await
        .expect("opened");
    assert_eq!(world.get(path, "pt-PT").await["label"], "Trabalho");
    // Opening it again writes nothing.
    let changes = "SELECT count(*) FROM audit_log";
    let before: i64 = sqlx::query_scalar(changes)
        .fetch_one(&pool)
        .await
        .expect("count");
    platform_device::plugins::upgrade(&world.store, world.workspace, world.owner)
        .await
        .expect("opened again");
    let after: i64 = sqlx::query_scalar(changes)
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(before, after);
    drop(pool);
    world.files.close_all().await;
}

#[tokio::test]
async fn a_synced_replica_names_what_the_server_describes_from_what_the_app_carries() {
    let server = World::new().await;
    let office = ObjectService::new(
        server.store.clone(),
        ObjectCaller::new(
            server.workspace,
            server.owner,
            [platform_objects::OBJECTS_MANAGE_PERMISSION.to_owned()].into(),
            vec![],
        ),
    );
    let directory = tempfile::tempdir().expect("dir");
    let files = device_databases(directory.path(), Arc::new(MemoryKeys::new()));
    let replica = ObjectService::new(
        Arc::new(SqliteObjectStore::new(files.clone())),
        ObjectCaller::new(
            server.workspace,
            server.owner,
            Default::default(),
            vec![Uuid::now_v7()],
        ),
    )
    .with_replica();
    // The server describes jobs only, and has since renamed one field.
    let (mut job, _) = office
        .describe("platform.fieldservice:job")
        .await
        .expect("job");
    let access = AccessFlags {
        read: true,
        ..AccessFlags::default()
    };
    for field in &mut job.fields {
        if field.api_name == "platform.fieldservice:status" {
            field.label = "Progress".into();
        }
    }
    replica
        .apply_remote_definitions(&[RemoteObject::from_definition(&job, access, None)])
        .await
        .expect("applied");
    let manifests: Vec<Manifest> = [(
        include_str!("../../../plugins/field-service/plugin.toml"),
        include_str!("../../../plugins/field-service/locales/pt.toml"),
    )]
    .into_iter()
    .map(|(toml, pt)| Manifest::parse_package(toml, [("pt", pt)]).expect("a package"))
    .collect();
    replica
        .put_carried_translations(&manifests)
        .await
        .expect("taken");
    assert!(office.put_carried_translations(&manifests).await.is_err());

    let member = replica.clone().speaking(Language::exact("pt-PT"));
    let named: Vec<String> = member
        .list_objects()
        .await
        .expect("objects")
        .into_iter()
        .map(|(object, _)| object.label)
        .collect();
    assert_eq!(named, ["Trabalho"], "nothing the server did not describe");
    let (job, _) = member
        .describe("platform.fieldservice:job")
        .await
        .expect("job");
    let status = job.field("platform.fieldservice:status").expect("status");
    assert_eq!(status.label, "Progress", "the server's newer label");
    let (job, _) = replica
        .describe("platform.fieldservice:job")
        .await
        .expect("job");
    assert_eq!(job.label, "Job");
    files.close_all().await;
    server.files.close_all().await;
}

/// A draft's labels are replaced only from definitions its member reads now.
#[tokio::test]
async fn a_draft_is_relabelled_only_from_what_the_member_reads() {
    const HIDDEN: &str = "platform.sales:email";
    let world = World::new().await;
    let role = Uuid::now_v7();
    let engine = |permissions: &[&str]| {
        ObjectService::new(
            world.store.clone(),
            ObjectCaller::new(
                world.workspace,
                world.owner,
                permissions.iter().map(|name| (*name).to_owned()).collect(),
                vec![role],
            ),
        )
    };
    let admin = engine(&[
        platform_objects::OBJECTS_MANAGE_PERMISSION,
        platform_objects::RECORDS_MODIFY_ALL_PERMISSION,
    ]);
    let (lead, _) = admin.describe("platform.sales:lead").await.expect("lead");
    let email = lead.field(HIDDEN).expect("email");
    admin
        .update_field(
            "platform.sales:lead",
            HIDDEN,
            serde_json::from_value(json!({
                "expected_version": email.version, "read_permission": "leads.email.read",
            }))
            .expect("a change"),
            platform_objects::MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("restricted");
    let draft = Uuid::now_v7();
    let member = engine(&[platform_objects::RECORDS_MODIFY_ALL_PERMISSION])
        .speaking(Language::exact("pt-PT"));
    member
        .put_local_draft(
            draft,
            serde_json::from_value(json!({
                "key": "[\"create\",\"platform.sales:lead\",1]",
                "kind": "create", "object": "platform.sales:lead",
                "document": {"format": 1, "objectLabel": "Lead", "kept": {"values": {
                    HIDDEN: {"label": "Email"},
                    "platform.sales:status": {"label": "Status", "options": {"new": "New"}},
                }}},
                "expected_revision": 0, "writer": "tab-1",
            }))
            .expect("a draft"),
        )
        .await
        .expect("kept");
    let read = member.local_draft(draft).await.expect("draft").document;
    assert_eq!(read["objectLabel"], "Potencial cliente");
    let kept = &read["kept"]["values"];
    assert_eq!(kept["platform.sales:status"]["label"], "Estado");
    assert_eq!(kept["platform.sales:status"]["options"]["new"], "Novo");
    assert_eq!(kept[HIDDEN]["label"], "Email", "a field they may not read");
    // Without the object, nothing of it is read either.
    let outsider = engine(&[]).speaking(Language::exact("pt-PT"));
    let read = outsider.local_draft(draft).await.expect("draft").document;
    assert_eq!(read["objectLabel"], "Lead");
    assert_eq!(read["kept"]["values"][HIDDEN]["label"], "Email");
    assert_eq!(
        read["kept"]["values"]["platform.sales:status"]["label"],
        "Status"
    );
    world.files.close_all().await;
}
