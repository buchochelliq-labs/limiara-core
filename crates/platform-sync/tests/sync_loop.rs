//! The sync loop against a server engine in the same process (ADR 0024
//! §3–4). `LocalTransport` answers as the workspace API does, with the
//! same JSON shapes (`crates/platform-objects-http/src/handlers.rs`), for the member as the
//! server sees them: sharing, object permissions and validation all apply
//! on the server's side. Both engines are SQLite workspaces in one store.

use async_trait::async_trait;
use platform_objects::composite::{CompositeOutcome, CompositeRequest};
use platform_objects::service::ListRecords;
use platform_objects::store::sqlite::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::*;
use platform_storage::sqlite::SqliteTenantDatabases;
use platform_sync::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use uuid::Uuid;

fn context() -> MutationContext {
    MutationContext::new(Uuid::now_v7())
}

fn body(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("object body")
}

fn caller(tenant: Uuid, user: Uuid, permissions: &[&str], roles: &[Uuid]) -> ObjectCaller {
    ObjectCaller::new(
        tenant,
        user,
        permissions
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        roles.to_vec(),
    )
}

fn user_reference(user: Option<Uuid>) -> Value {
    user.map_or(Value::Null, |id| json!({"id": id, "name": null}))
}

/// `record_json` with the caller's rights, as `GET .../records/{id}` sends.
fn record_json(object: &str, record: &Record) -> Value {
    let mut value = json!({
        "id": record.public_id,
        "object": object,
        "name": record.name,
        "owner": user_reference(record.owner_id),
        "created_at": record.created_at,
        "created_by": user_reference(record.created_by),
        "updated_at": record.updated_at,
        "updated_by": user_reference(record.updated_by),
        "touched_at": record.touched_at,
        "version": record.version,
        "archived_at": record.archived_at,
        "is_deleted": record.deleted_at.is_some(),
        "deleted_at": record.deleted_at,
    });
    let map = value.as_object_mut().expect("record");
    for (key, field_value) in &record.values {
        map.insert(key.clone(), field_value.clone());
    }
    if let Some(notes) = &record.notes {
        map.insert("notes".into(), json!(notes));
    }
    map.insert("related".into(), json!({}));
    map.insert("access".into(), json!({"read": true}));
    value
}

fn field_json(field: &FieldDefinition) -> Value {
    json!({
        "api_name": field.api_name,
        "label": field.label,
        "description": field.description,
        "field_type": field.field_type,
        "origin": field.origin,
        "required": field.required,
        "unique": field.unique,
        "indexed": field.is_indexed(),
        "searchable": field.searchable,
        "track_history": field.track_history,
        "max_length": field.max_length,
        "scale": field.scale,
        "options": field.options,
        "default_value": field.default_value,
        "reference_object": field.reference_object,
        "delete_behaviour": field.delete_behaviour,
        "lookup_filter": field.lookup_filter,
        "formula": field.formula,
        "formula_type": field.formula_type,
        "rollup": field.rollup,
        "position": field.position,
        "version": field.version,
    })
}

fn object_json(object: &ObjectDefinition, access: AccessFlags, with_fields: bool) -> Value {
    let mut value = json!({
        "api_name": object.api_name,
        "label": object.label,
        "plural_label": object.plural_label,
        "description": object.description,
        "origin": object.origin,
        "owner_plugin": object.owner_plugin,
        "key_prefix": object.key_prefix,
        "name_label": object.name_label,
        "sharing_model": object.sharing_model,
        "grant_hierarchy": object.grant_hierarchy,
        "track_history": object.track_history,
        "searchable": object.searchable,
        "in_navigation": object.in_navigation,
        "notes_enabled": object.notes_enabled,
        "path_field": object.path_field,
        "calendar_start": object.calendar_start,
        "calendar_end": object.calendar_end,
        "device_pin": object.device_pin,
        "version": object.version,
        "created_at": object.created_at,
        "updated_at": object.updated_at,
        "access": access,
    });
    if with_fields {
        value.as_object_mut().expect("object").insert(
            "fields".into(),
            Value::Array(object.fields.iter().map(field_json).collect()),
        );
    }
    value
}

fn problem(error: &ObjectError) -> (u16, Value) {
    let (status, code) = match error {
        ObjectError::NotFound => (404, "resource.unavailable"),
        ObjectError::PermissionDenied => (403, "auth.permission_denied"),
        ObjectError::Validation(_) => (400, "validation.failed"),
        ObjectError::VersionConflict => (409, "records.version_conflict"),
        ObjectError::Conflict(code) => (409, *code),
        _ => (500, "platform.unexpected"),
    };
    (status, json!({"status": status, "code": code}))
}

/// The workspace API for one member, in process.
struct LocalTransport {
    server: ObjectService,
    /// The next resumed change page answers `410 changes.position_expired`.
    expire: AtomicBool,
    /// Every call answers `401 auth.device_wipe_required`.
    wipe: AtomicBool,
    /// After the next composite request, the administrator adds a field
    /// and the member fills it in on this record, while the sync runs.
    define_during_push: std::sync::Mutex<Option<(ObjectService, String)>>,
    /// How long a stream stays open before the server ends it.
    stream_lifetime: std::sync::Mutex<std::time::Duration>,
    /// Streams opened so far.
    streams: std::sync::atomic::AtomicUsize,
    /// Change pages never answer, like a server that stopped responding.
    hang: AtomicBool,
    /// How long each change page takes, like a slow connection.
    slow: std::sync::Mutex<std::time::Duration>,
    /// Every call fails, like a device without a connection.
    down: AtomicBool,
    /// Record pages fail, like a connection lost while reading them.
    no_records: AtomicBool,
    /// How many more record pages answer before the connection drops.
    records_left: std::sync::Mutex<Option<usize>>,
    /// The workspace's members and roles, as `GET /users` and `/roles` list them.
    directory: std::sync::Mutex<ReplicaDirectory>,
    /// The member's appearance as `/me/appearance` keeps it: `None` until
    /// chosen (ADR 0047 §8).
    appearance: std::sync::Mutex<Option<MemberAppearanceChoice>>,
    /// The server has no `/me/appearance`, like one older than the route.
    no_appearance: AtomicBool,
    /// The server has no `/objects/workspace-settings`, like an older one.
    no_settings: AtomicBool,
    /// Answers the draft expiry with a server error.
    drafts_fail: AtomicBool,
    /// Workspace settings sent in full, rather than answered unchanged.
    settings_sent: std::sync::atomic::AtomicUsize,
    /// After the next settings request is answered, an administrator makes
    /// this change to the settings, while the sync runs.
    settings_during_sync: std::sync::Mutex<Option<(ObjectService, Value)>>,
    /// Saves to Contacts answer `500`, like a server failing only there.
    exports_fail: AtomicBool,
}

impl LocalTransport {
    fn check(&self) -> Result<(), SyncError> {
        if self.down.load(Ordering::Relaxed) {
            return Err(SyncError::Transport("no connection".into()));
        }
        if self.wipe.load(Ordering::Relaxed) {
            Err(SyncError::WipeRequired)
        } else {
            Ok(())
        }
    }
}

fn server_error(error: ObjectError) -> SyncError {
    let (status, body) = problem(&error);
    SyncError::Server {
        status,
        code: body["code"].as_str().unwrap_or_default().to_owned(),
    }
}

#[async_trait]
impl SyncTransport for LocalTransport {
    async fn objects(&self) -> Result<Vec<Value>, SyncError> {
        self.check()?;
        let objects = self.server.list_objects().await.map_err(server_error)?;
        Ok(objects
            .iter()
            .filter(|(_, access)| access.read)
            .map(|(object, access)| object_json(object, *access, false))
            .collect())
    }

    async fn describe(&self, api_name: &str) -> Result<Option<Value>, SyncError> {
        self.check()?;
        match self.server.describe(api_name).await {
            Ok((object, access)) => Ok(Some(object_json(&object, access, true))),
            Err(ObjectError::NotFound) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn validation_rules(&self, api_name: &str) -> Result<Option<Vec<Value>>, SyncError> {
        self.check()?;
        match self.server.validation_rules(api_name).await {
            Ok(rules) => Ok(Some(
                rules
                    .iter()
                    .map(|rule| {
                        json!({
                            "name": rule.name,
                            "description": rule.description,
                            "condition": rule.condition,
                            "message": rule.message,
                            "error_field": rule.error_field,
                            "active": rule.active,
                            "version": rule.version,
                        })
                    })
                    .collect(),
            )),
            Err(ObjectError::PermissionDenied | ObjectError::NotFound) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn assistant_policy(&self) -> Result<Option<Value>, SyncError> {
        self.check()?;
        match self.server.assistant_policy().await {
            Ok(policy) => Ok(Some(json!(policy))),
            Err(ObjectError::PermissionDenied | ObjectError::NotFound) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn workspace_settings(&self, known_version: i64) -> Result<Option<Value>, SyncError> {
        self.check()?;
        if self.no_settings.load(Ordering::Relaxed) {
            return Ok(None);
        }
        // Read as the member, as `GET .../objects/workspace-settings` is:
        // `If-None-Match` naming the version answers `304`.
        let settings = self
            .server
            .workspace_settings()
            .await
            .map_err(server_error)?;
        let during = self.settings_during_sync.lock().expect("hook").take();
        if let Some((admin, mut change)) = during {
            let version = admin.workspace_settings().await.expect("read").version;
            change["expected_version"] = json!(version);
            admin
                .update_workspace_settings(
                    serde_json::from_value(change).expect("change"),
                    context(),
                )
                .await
                .expect("changed during the sync");
        }
        if settings.version == known_version {
            return Ok(None);
        }
        self.settings_sent.fetch_add(1, Ordering::Relaxed);
        Ok(Some(json!({
            "time_zone": settings.time_zone,
            "default_theme": settings.default_theme,
            "address_lookup": settings.address_lookup,
            "contacts_export_ios": settings.contacts_export_ios,
            "effective_time_zone": settings.zone().name(),
            "version": settings.version,
            "updated_at": settings.updated_at,
            "updated_by": user_reference(settings.updated_by),
        })))
    }

    async fn draft_expiry_days(&self) -> Result<Option<i32>, SyncError> {
        self.check()?;
        if self.drafts_fail.load(Ordering::Relaxed) {
            return Err(SyncError::Server {
                status: 500,
                code: "internal".into(),
            });
        }
        // Read as the member, as `GET .../objects/draft-settings` is.
        let settings = self.server.draft_settings().await.map_err(server_error)?;
        Ok(Some(settings.expiry_days))
    }

    async fn quick_actions(&self, api_name: &str) -> Result<Option<Vec<Value>>, SyncError> {
        self.check()?;
        match self.server.quick_actions(api_name).await {
            Ok(actions) => Ok(Some(
                actions
                    .iter()
                    .map(|action| {
                        json!({
                            "name": action.name,
                            "label": action.label,
                            "kind": action.kind,
                            "position": action.position,
                            "target_object": action.target_object,
                            "target_field": action.target_field,
                            "fields": action.fields,
                            "presets": action.presets,
                            "version": action.version,
                            "created_at": action.created_at,
                            "created_by": user_reference(action.created_by),
                            "updated_at": action.updated_at,
                            "updated_by": user_reference(action.updated_by),
                        })
                    })
                    .collect(),
            )),
            Err(ObjectError::PermissionDenied | ObjectError::NotFound) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn composite(
        &self,
        request: &CompositeRequest,
    ) -> Result<Vec<CompositeResult>, SyncError> {
        self.check()?;
        // The request goes over the wire as JSON.
        let request: CompositeRequest =
            serde_json::from_value(serde_json::to_value(request).expect("encode")).expect("decode");
        let objects: BTreeMap<String, String> = request
            .operations
            .iter()
            .map(|operation| {
                (
                    operation.reference().to_owned(),
                    operation.object().to_owned(),
                )
            })
            .collect();
        // The workspace API names the device its token verified.
        let outcomes = self
            .server
            .composite(
                &request,
                context().with_source(MutationSource::device(Some(DEVICE_ID))),
            )
            .await
            .map_err(server_error)?;
        let during = self.define_during_push.lock().expect("hook").take();
        if let Some((admin, id)) = during {
            admin
                .create_field(ACCOUNT, field("late", FieldType::Text), context())
                .await
                .expect("late field");
            let current = self
                .server
                .get_record(ACCOUNT, &id, false)
                .await
                .expect("record");
            self.server
                .update_record(
                    ACCOUNT,
                    &id,
                    current.version,
                    &body(json!({"custom:late": "arrived"})),
                    context(),
                )
                .await
                .expect("late value");
        }
        Ok(outcomes
            .into_iter()
            .map(|(reference, outcome)| {
                let (status, body) = match outcome {
                    CompositeOutcome::Done { record, created } => (
                        if created { 201 } else { 200 },
                        record_json(&objects[&reference], &record),
                    ),
                    CompositeOutcome::Failed(error) => problem(&error),
                    CompositeOutcome::RolledBack => (409, json!({"code": "composite.rolled_back"})),
                    CompositeOutcome::NotRun => (424, json!({"code": "composite.not_run"})),
                };
                CompositeResult {
                    reference,
                    status,
                    body,
                }
            })
            .collect())
    }

    async fn record(&self, api_name: &str, public_id: &str) -> Result<Option<Value>, SyncError> {
        self.check()?;
        match self.server.get_record(api_name, public_id, true).await {
            Ok(record) => Ok(Some(record_json(api_name, &record))),
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn changes(&self, after: Option<i64>, limit: u16) -> Result<ChangesPage, SyncError> {
        self.check()?;
        if self.hang.load(Ordering::Relaxed) {
            std::future::pending::<()>().await;
        }
        let slow = *self.slow.lock().expect("lock");
        if !slow.is_zero() {
            tokio::time::sleep(slow).await;
        }
        if after.is_some() && self.expire.swap(false, Ordering::Relaxed) {
            return Err(SyncError::PositionExpired);
        }
        let page = self
            .server
            .list_changes(after, Some(limit), None)
            .await
            .map_err(server_error)?;
        Ok(ChangesPage {
            entries: page
                .changes
                .iter()
                .map(|(object, change)| ChangeEntry {
                    position: change.position,
                    object: object.clone(),
                    record: change.public_id.clone(),
                    kind: change.kind.as_str().to_owned(),
                })
                .collect(),
            next_after: page.next_after,
            head: page.head,
            metadata_version: page.metadata_version,
            purges: page.purges,
        })
    }

    /// The server's stream, as `stream_changes` produces it: a `metadata`
    /// event whenever the version moves, then each visible change, polling
    /// until the stream's lifetime ends.
    async fn stream(&self, after: Option<i64>) -> Result<EventStream, SyncError> {
        use futures_util::StreamExt;
        self.check()?;
        if after.is_some() && self.expire.swap(false, Ordering::Relaxed) {
            return Err(SyncError::PositionExpired);
        }
        self.server
            .list_changes(after, Some(1), None)
            .await
            .map_err(server_error)?;
        self.streams.fetch_add(1, Ordering::Relaxed);
        let lifetime = *self.stream_lifetime.lock().expect("lifetime");
        // Like the server, a task of its own produces the events, so a
        // client that stops reading for a while holds no server transaction.
        let (events, received) = tokio::sync::mpsc::channel(64);
        let server = self.server.clone();
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + lifetime;
            let mut after = after;
            let mut metadata = None;
            while tokio::time::Instant::now() < deadline {
                let Ok(page) = server.list_changes(after, Some(200), None).await else {
                    return;
                };
                let mut batch = Vec::new();
                if metadata != Some(page.metadata_version) {
                    metadata = Some(page.metadata_version);
                    batch.push(StreamEvent::Metadata(page.metadata_version));
                }
                for (object, change) in &page.changes {
                    batch.push(StreamEvent::Change(ChangeEntry {
                        position: change.position,
                        object: object.clone(),
                        record: change.public_id.clone(),
                        kind: change.kind.as_str().to_owned(),
                    }));
                }
                let moved = Some(page.next_after) != after;
                after = Some(page.next_after);
                for event in batch {
                    if events.send(Ok(event)).await.is_err() {
                        return;
                    }
                }
                if !moved {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
        });
        Ok(
            futures_util::stream::unfold(received, |mut received| async move {
                received.recv().await.map(|event| (event, received))
            })
            .boxed(),
        )
    }

    async fn records_page(
        &self,
        api_name: &str,
        cursor: Option<&str>,
    ) -> Result<RecordsPage, SyncError> {
        self.check()?;
        if self.no_records.load(Ordering::Relaxed) {
            return Err(SyncError::Transport("connection lost".into()));
        }
        if let Some(left) = self.records_left.lock().expect("pages").as_mut() {
            if *left == 0 {
                return Err(SyncError::Transport("connection lost".into()));
            }
            *left -= 1;
        }
        let page = self
            .server
            .list_records(
                api_name,
                ListRecords {
                    status: RecordStatus::Any,
                    sort: RecordSort::TouchedAt,
                    direction: SortDirection::Asc,
                    limit: Some(2),
                    cursor: cursor.map(str::to_owned),
                    ..ListRecords::default()
                },
            )
            .await
            .map_err(server_error)?;
        Ok(RecordsPage {
            records: page
                .records
                .iter()
                .map(|record| record_json(api_name, record))
                .collect(),
            next_cursor: page.next_cursor,
        })
    }

    async fn directory(&self) -> Result<ReplicaDirectory, SyncError> {
        self.check()?;
        Ok(self.directory.lock().expect("directory").clone())
    }

    async fn appearance(&self) -> Result<Option<MemberAppearanceChoice>, SyncError> {
        self.check()?;
        if self.no_appearance.load(Ordering::Relaxed) {
            return Err(SyncError::Server {
                status: 404,
                code: "resource.unavailable".into(),
            });
        }
        Ok(self.appearance.lock().expect("appearance").clone())
    }

    async fn set_appearance(&self, choice: &MemberAppearanceChoice) -> Result<(), SyncError> {
        self.check()?;
        if self.no_appearance.load(Ordering::Relaxed) {
            return Err(SyncError::Server {
                status: 404,
                code: "resource.unavailable".into(),
            });
        }
        *self.appearance.lock().expect("appearance") = Some(choice.clone());
        Ok(())
    }

    async fn device_contacts_export(
        &self,
        export: &platform_objects::device_exports::DeviceContactsExport,
    ) -> Result<(), SyncError> {
        self.check()?;
        if self.exports_fail.load(Ordering::Relaxed) {
            return Err(SyncError::Server {
                status: 500,
                code: "internal".into(),
            });
        }
        self.server
            .record_device_contacts_export(
                &export.object,
                &export.record,
                Some(export.id),
                Some(export.exported_at),
                MutationContext::new(uuid::Uuid::now_v7()),
            )
            .await
            .map_err(server_error)
    }

    async fn revocations(
        &self,
        records: &BTreeMap<String, Vec<String>>,
    ) -> Result<BTreeMap<String, Vec<String>>, SyncError> {
        self.check()?;
        assert!(records.values().map(Vec::len).sum::<usize>() <= 1_000);
        self.server.revocations(records).await.map_err(server_error)
    }

    async fn before_save_automations(
        &self,
        api_name: &str,
    ) -> Result<Option<Vec<Value>>, SyncError> {
        self.check()?;
        match self.server.replica_automations(api_name).await {
            Ok(automations) => Ok(Some(
                automations
                    .iter()
                    .map(|automation| {
                        json!({
                            "name": automation.name,
                            "description": automation.description,
                            "trigger": automation.trigger,
                            "condition": automation.condition,
                            "actions": automation.actions,
                            "version": automation.version,
                        })
                    })
                    .collect(),
            )),
            Err(ObjectError::PermissionDenied | ObjectError::NotFound) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn pinned(&self) -> Result<Option<BTreeMap<String, Vec<String>>>, SyncError> {
        self.check()?;
        self.server
            .pinned_records()
            .await
            .map(Some)
            .map_err(server_error)
    }
}

const ACCOUNT: &str = "custom:account";
/// The device the server's workspace API verified.
const DEVICE_ID: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0d1c);
const CONTACT: &str = "custom:contact";

struct World {
    _directory: tempfile::TempDir,
    databases: Arc<SqliteTenantDatabases>,
    store: Arc<dyn ObjectStore>,
    tenant: Uuid,
    admin: ObjectService,
    member_id: Uuid,
    role: Uuid,
    /// The member as the server sees them.
    member: ObjectService,
    client: SyncClient<LocalTransport>,
}

impl World {
    async fn new() -> Self {
        Self::build(|client| client).await
    }

    async fn build(
        configure: impl FnOnce(SyncClient<LocalTransport>) -> SyncClient<LocalTransport>,
    ) -> Self {
        let directory = tempfile::tempdir().expect("temp dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = Uuid::now_v7();
        let admin = ObjectService::new(
            store.clone(),
            caller(
                tenant,
                Uuid::now_v7(),
                &[OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION],
                &[],
            ),
        );
        let role = Uuid::now_v7();
        for (name, label) in [("account", "Account"), ("contact", "Contact")] {
            admin
                .create_object(
                    CreateObject {
                        name: name.into(),
                        label: label.into(),
                        plural_label: format!("{label}s"),
                        description: None,
                        name_label: None,
                        sharing_model: Some(SharingModel::Private),
                        grant_hierarchy: None,
                        track_history: None,
                        searchable: None,
                        in_navigation: None,
                        notes_enabled: None,
                    },
                    context(),
                )
                .await
                .expect("object");
            admin
                .set_object_permission(
                    &format!("custom:{name}"),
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
        }
        let mut tier = field("tier", FieldType::Text);
        tier.indexed = true;
        admin
            .create_field(ACCOUNT, tier, context())
            .await
            .expect("tier");
        admin
            .create_field(ACCOUNT, field("notes", FieldType::Text), context())
            .await
            .expect("notes");
        let mut employer = field("employer", FieldType::Lookup);
        employer.reference_object = Some(ACCOUNT.into());
        admin
            .create_field(CONTACT, employer, context())
            .await
            .expect("employer");

        let member_id = Uuid::now_v7();
        let member = ObjectService::new(store.clone(), caller(tenant, member_id, &[], &[role]));
        let device = ObjectService::new(
            store.clone(),
            caller(Uuid::now_v7(), member_id, &[], &[Uuid::now_v7()]),
        )
        .with_replica()
        .with_client_ids();
        let client = configure(SyncClient::new(
            device,
            LocalTransport {
                server: ObjectService::new(store.clone(), caller(tenant, member_id, &[], &[role])),
                expire: AtomicBool::new(false),
                wipe: AtomicBool::new(false),
                define_during_push: std::sync::Mutex::new(None),
                stream_lifetime: std::sync::Mutex::new(std::time::Duration::from_secs(30)),
                streams: std::sync::atomic::AtomicUsize::new(0),
                hang: AtomicBool::new(false),
                slow: std::sync::Mutex::new(std::time::Duration::ZERO),
                down: AtomicBool::new(false),
                no_records: AtomicBool::new(false),
                records_left: std::sync::Mutex::new(None),
                directory: std::sync::Mutex::new(ReplicaDirectory {
                    members: BTreeMap::from([(member_id, "Ada Lovelace".to_owned())]),
                    roles: BTreeMap::from([(role, "Sales".to_owned())]),
                }),
                appearance: std::sync::Mutex::new(None),
                no_appearance: AtomicBool::new(false),
                no_settings: AtomicBool::new(false),
                drafts_fail: AtomicBool::new(false),
                settings_sent: std::sync::atomic::AtomicUsize::new(0),
                settings_during_sync: std::sync::Mutex::new(None),
                exports_fail: AtomicBool::new(false),
            },
        ));
        Self {
            _directory: directory,
            databases: databases.clone(),
            store,
            tenant,
            admin,
            member_id,
            role,
            member,
            client,
        }
    }

    fn device(&self) -> &ObjectService {
        self.client.engine()
    }

    async fn sync(&self) -> SyncReport {
        self.client.sync_once(context()).await.expect("sync")
    }

    async fn on_server(&self, object: &str, id: &str) -> Record {
        self.admin
            .get_record(object, id, true)
            .await
            .expect("server record")
    }

    async fn on_device(&self, object: &str, id: &str) -> Option<Record> {
        match self.device().get_record(object, id, true).await {
            Ok(record) => Some(record),
            Err(ObjectError::NotFound) => None,
            Err(error) => panic!("device read: {error:?}"),
        }
    }

    async fn edit(&self, engine: &ObjectService, object: &str, id: &str, values: Value) -> Record {
        let current = engine.get_record(object, id, true).await.expect("record");
        engine
            .update_record(object, id, current.version, &body(values), context())
            .await
            .expect("edit")
    }

    async fn create(&self, engine: &ObjectService, object: &str, values: Value) -> Record {
        engine
            .create_record(object, &body(values), context())
            .await
            .expect("create")
    }
}

fn field(name: &str, kind: FieldType) -> CreateField {
    CreateField {
        name: name.into(),
        label: name.into(),
        field_type: kind,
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
    }
}

fn tier(record: &Record) -> Option<&str> {
    record.values.get("custom:tier").and_then(Value::as_str)
}

#[tokio::test]
async fn the_first_sync_takes_definitions_then_every_visible_record() {
    let world = World::new().await;
    let mut mine = Vec::new();
    for name in ["One", "Two", "Three"] {
        mine.push(
            world
                .create(
                    &world.member,
                    ACCOUNT,
                    json!({"name": name, "custom:tier": "gold"}),
                )
                .await,
        );
    }
    let hidden = world
        .create(&world.admin, ACCOUNT, json!({"name": "Hidden"}))
        .await;

    let report = world.sync().await;
    let definitions = report
        .definitions
        .clone()
        .expect("definitions on the first sync");
    assert_eq!(definitions.objects, vec![ACCOUNT, CONTACT]);
    assert!(report.resynced);
    assert_eq!(report.pulled, 3, "{report:?}");
    for record in &mine {
        let local = world
            .on_device(ACCOUNT, &record.public_id)
            .await
            .expect("held");
        assert_eq!(local.version, record.version);
        assert_eq!(tier(&local), Some("gold"));
    }
    assert!(world.on_device(ACCOUNT, &hidden.public_id).await.is_none());
    let positions = world.device().sync_positions().await.expect("positions");
    let head = world
        .member
        .list_changes(None, Some(1), None)
        .await
        .expect("head")
        .head;
    assert_eq!(positions.pulled, Some(head));

    // Nothing moved: the next sync stores nothing and takes no definitions.
    let again = world.sync().await;
    assert!(again.definitions.is_none() && !again.resynced);
    assert_eq!(again.pulled, 0);
    assert!(again.pushed.is_empty());
}

#[tokio::test]
async fn offline_records_push_with_their_ids_and_server_edits_pull() {
    let world = World::new().await;
    world.sync().await;

    let acme = world
        .create(
            world.device(),
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "gold"}),
        )
        .await;
    let ada = world
        .create(
            world.device(),
            CONTACT,
            json!({"name": "Ada", "custom:employer": acme.public_id}),
        )
        .await;
    let report = world.sync().await;
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    assert!(world.device().push_queue().await.expect("queue").is_empty());
    let server_ada = world.on_server(CONTACT, &ada.public_id).await;
    assert_eq!(
        server_ada.values.get("custom:employer"),
        Some(&json!(acme.public_id))
    );
    assert_eq!(
        world
            .device()
            .remote_version(CONTACT, &ada.public_id)
            .await
            .expect("version"),
        Some(server_ada.version)
    );

    // The member edits on the web; the device pulls it.
    world
        .edit(
            &world.member,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "platinum"}),
        )
        .await;
    let report = world.sync().await;
    assert_eq!(report.pulled, 1, "{report:?}");
    let local = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(tier(&local), Some("platinum"));
    assert!(world.device().push_queue().await.expect("queue").is_empty());
}

#[tokio::test]
async fn conflicts_merge_on_their_own_or_wait_for_the_member() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "gold"}),
        )
        .await;
    world.sync().await;

    // Different fields: the push meets a version conflict, merges and goes
    // again in the same sync.
    world
        .edit(
            world.device(),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "silver"}),
        )
        .await;
    world
        .edit(
            &world.member,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:notes": "call back"}),
        )
        .await;
    let report = world.sync().await;
    assert_eq!(
        report.merged,
        vec![(ACCOUNT.to_owned(), acme.public_id.clone())]
    );
    assert!(report.conflicts.is_empty());
    let server = world.on_server(ACCOUNT, &acme.public_id).await;
    assert_eq!(tier(&server), Some("silver"));
    assert_eq!(server.values.get("custom:notes"), Some(&json!("call back")));
    assert!(world.device().push_queue().await.expect("queue").is_empty());

    // The same field: the member chooses.
    world
        .edit(
            world.device(),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "bronze"}),
        )
        .await;
    world
        .edit(
            &world.member,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "diamond"}),
        )
        .await;
    let report = world.sync().await;
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    let pending = &report.conflicts[0];
    assert_eq!(pending.public_id, acme.public_id);
    assert_eq!(pending.merge.conflicts[0].field, "custom:tier");
    assert_eq!(pending.merge.conflicts[0].local, json!("bronze"));
    assert_eq!(pending.merge.conflicts[0].server, json!("diamond"));
    // Still waiting: the next sync neither loops nor loses the edit.
    let report = world.sync().await;
    assert_eq!(report.conflicts.len(), 1);
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("bronze")
    );

    world
        .client
        .settle(
            ACCOUNT,
            &acme.public_id,
            &Choices {
                fields: BTreeMap::from([("custom:tier".to_owned(), Side::Local)]),
                keep_deletion: None,
            },
            context(),
        )
        .await
        .expect("settle");
    let report = world.sync().await;
    assert!(report.conflicts.is_empty(), "{report:?}");
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("bronze")
    );
}

#[tokio::test]
async fn new_definitions_arrive_before_the_records_that_use_them() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;

    world
        .admin
        .create_field(ACCOUNT, field("region", FieldType::Text), context())
        .await
        .expect("region");
    world
        .edit(
            &world.member,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:region": "north"}),
        )
        .await;
    let report = world.sync().await;
    let definitions = report.definitions.clone().expect("definitions moved");
    assert_eq!(definitions.fields, vec!["custom:account.custom:region"]);
    let local = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(local.values.get("custom:region"), Some(&json!("north")));
    let positions = world.device().sync_positions().await.expect("positions");
    let page = world
        .member
        .list_changes(None, Some(1), None)
        .await
        .expect("page");
    assert_eq!(positions.metadata_version, Some(page.metadata_version));
}

#[tokio::test]
async fn definitions_that_move_during_a_sync_are_taken_before_the_pull() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let other = world
        .create(&world.member, ACCOUNT, json!({"name": "Other"}))
        .await;
    world.sync().await;
    world
        .edit(
            world.device(),
            ACCOUNT,
            &other.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    *world
        .client
        .transport()
        .define_during_push
        .lock()
        .expect("hook") = Some((
        ObjectService::new(world.store.clone(), world.admin.caller().clone()),
        acme.public_id.clone(),
    ));
    let report = world.sync().await;
    assert_eq!(
        report.definitions.expect("taken mid-sync").fields,
        vec!["custom:account.custom:late"]
    );
    let local = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(local.values.get("custom:late"), Some(&json!("arrived")));
}

#[tokio::test]
async fn an_expired_position_takes_new_definitions_before_reading_again() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let other = world
        .create(&world.member, ACCOUNT, json!({"name": "Other"}))
        .await;
    world.sync().await;
    world
        .edit(
            world.device(),
            ACCOUNT,
            &other.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    // Definitions move after the sync's first look, then the pull finds its
    // position expired.
    *world
        .client
        .transport()
        .define_during_push
        .lock()
        .expect("hook") = Some((
        ObjectService::new(world.store.clone(), world.admin.caller().clone()),
        acme.public_id.clone(),
    ));
    world
        .client
        .transport()
        .expire
        .store(true, Ordering::Relaxed);
    let report = world.sync().await;
    assert!(report.resynced, "{report:?}");
    let local = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(local.values.get("custom:late"), Some(&json!("arrived")));
}

#[tokio::test]
async fn objects_the_member_may_read_later_bring_their_existing_records() {
    let world = World::new().await;
    world
        .admin
        .create_object(
            CreateObject {
                name: "region".into(),
                label: "Region".into(),
                plural_label: "Regions".into(),
                description: None,
                name_label: None,
                sharing_model: Some(SharingModel::ReadWrite),
                grant_hierarchy: None,
                track_history: None,
                searchable: None,
                in_navigation: None,
                notes_enabled: None,
            },
            context(),
        )
        .await
        .expect("region");
    let north = world
        .create(&world.admin, "custom:region", json!({"name": "North"}))
        .await;
    let south = world
        .create(&world.admin, "custom:region", json!({"name": "South"}))
        .await;
    world.sync().await;
    assert!(world
        .on_device("custom:region", &north.public_id)
        .await
        .is_none());

    // A grant moves the definitions but leaves nothing in the change log.
    world
        .admin
        .set_object_permission(
            "custom:region",
            world.role,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant");
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    for record in [&north, &south] {
        assert!(
            world
                .on_device("custom:region", &record.public_id)
                .await
                .is_some(),
            "{report:?}"
        );
    }
}

async fn set_notes(world: &World, enabled: bool) {
    let (object, _) = world.admin.describe(ACCOUNT).await.expect("account");
    world
        .admin
        .update_object(
            ACCOUNT,
            serde_json::from_value::<UpdateObject>(json!({
                "expected_version": object.version,
                "notes_enabled": enabled,
            }))
            .expect("change"),
            context(),
        )
        .await
        .expect("notes setting");
}

#[tokio::test]
async fn notes_turned_on_arrive_even_when_the_first_reading_is_cut_off() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "notes": "Prefers mornings"}),
        )
        .await;
    set_notes(&world, false).await;
    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.notes, None);

    // Notes come back on, and the connection drops while the device reads
    // the records again for them, after it took the new definitions.
    set_notes(&world, true).await;
    world
        .client
        .transport()
        .no_records
        .store(true, Ordering::Relaxed);
    world
        .client
        .sync_once(context())
        .await
        .expect_err("the reading is cut off");
    world
        .client
        .transport()
        .no_records
        .store(false, Ordering::Relaxed);

    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.notes.as_deref(), Some("Prefers mornings"));
}

#[tokio::test]
async fn a_cut_off_notes_reading_for_an_object_since_lost_stops_no_sync() {
    let world = World::new().await;
    world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "notes": "Prefers mornings"}),
        )
        .await;
    set_notes(&world, false).await;
    world.sync().await;

    // The reading for notes is cut off, then the member loses the object
    // before the device tries again.
    set_notes(&world, true).await;
    world
        .client
        .transport()
        .no_records
        .store(true, Ordering::Relaxed);
    world
        .client
        .sync_once(context())
        .await
        .expect_err("the reading is cut off");
    world
        .client
        .transport()
        .no_records
        .store(false, Ordering::Relaxed);
    world
        .admin
        .set_object_permission(ACCOUNT, world.role, AccessFlags::default(), context())
        .await
        .expect("revoke");

    // Every later sync still runs, and other objects keep arriving.
    let bob = world
        .create(&world.member, CONTACT, json!({"name": "Bob"}))
        .await;
    world.sync().await;
    world.sync().await;
    assert!(world.on_device(CONTACT, &bob.public_id).await.is_some());
    assert!(world
        .device()
        .pending_record_loads()
        .await
        .expect("reloads")
        .is_empty());
}

#[tokio::test]
async fn an_object_made_readable_brings_every_record_though_its_reading_is_cut_off() {
    let world = World::new().await;
    world
        .admin
        .create_object(
            CreateObject {
                name: "region".into(),
                label: "Region".into(),
                plural_label: "Regions".into(),
                description: None,
                name_label: None,
                sharing_model: Some(SharingModel::ReadWrite),
                grant_hierarchy: None,
                track_history: None,
                searchable: None,
                in_navigation: None,
                notes_enabled: None,
            },
            context(),
        )
        .await
        .expect("region");
    let mut regions = Vec::new();
    for name in ["North", "South", "East", "West", "Centre"] {
        regions.push(
            world
                .create(&world.admin, "custom:region", json!({"name": name}))
                .await,
        );
    }
    world.sync().await;

    // The grant arrives, and the connection drops after the first page of
    // the object's records (two of five).
    world
        .admin
        .set_object_permission(
            "custom:region",
            world.role,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant");
    *world.client.transport().records_left.lock().expect("pages") = Some(1);
    world
        .client
        .sync_once(context())
        .await
        .expect_err("the reading is cut off");
    *world.client.transport().records_left.lock().expect("pages") = None;

    world.sync().await;
    for region in &regions {
        assert!(
            world
                .on_device("custom:region", &region.public_id)
                .await
                .is_some(),
            "{} is missing",
            region.name
        );
    }
}

#[tokio::test]
async fn records_the_member_loses_are_forgotten_after_a_reconnect() {
    let world = World::new().await;
    let kept = world
        .create(&world.member, ACCOUNT, json!({"name": "Kept"}))
        .await;
    let lost = world
        .create(&world.member, ACCOUNT, json!({"name": "Lost"}))
        .await;
    world.sync().await;
    assert!(world.on_device(ACCOUNT, &lost.public_id).await.is_some());

    // Ownership moves away; under a private sharing model the member can no
    // longer read it, and the change log stops naming it.
    let admin_id = world.admin.caller().user_id();
    world
        .admin
        .change_owner(ACCOUNT, &lost.public_id, admin_id, lost.version, context())
        .await
        .expect("transfer");
    let report = world.sync().await;
    assert_eq!(
        report.revoked, 0,
        "the revocation set waits for a reconnect"
    );
    world.client.reconnected();
    let report = world.sync().await;
    assert_eq!(report.revoked, 1, "{report:?}");
    assert!(world.on_device(ACCOUNT, &lost.public_id).await.is_none());
    assert!(world.on_device(ACCOUNT, &kept.public_id).await.is_some());
}

#[tokio::test]
async fn an_expired_position_reads_every_record_again() {
    let world = World::new().await;
    world.sync().await;
    let late = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Late", "custom:tier": "gold"}),
        )
        .await;
    world
        .client
        .transport()
        .expire
        .store(true, Ordering::Relaxed);
    let report = world.sync().await;
    assert!(report.resynced);
    assert!(world.on_device(ACCOUNT, &late.public_id).await.is_some());
}

#[tokio::test]
async fn a_change_the_server_refuses_waits_for_the_member() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    // The rule arrives after the edit was made offline, so the device could
    // not check it and the push is refused.
    world
        .admin
        .create_validation_rule(
            ACCOUNT,
            CreateValidationRule {
                name: "tier_known".into(),
                description: None,
                condition: "custom:tier = \"unknown\"".into(),
                message: "Choose a tier".into(),
                error_field: None,
                active: Some(true),
            },
            context(),
        )
        .await
        .expect("rule");
    world
        .edit(
            world.device(),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "unknown"}),
        )
        .await;
    let report = world.sync().await;
    assert_eq!(report.pushed.len(), 1, "one request, no loop: {report:?}");
    assert_eq!(
        report.pushed[0].failed,
        vec![(
            ACCOUNT.to_owned(),
            acme.public_id.clone(),
            "validation.failed".to_owned()
        )]
    );
    // It stays queued for the member to change.
    assert_eq!(
        world
            .device()
            .push_queue()
            .await
            .expect("queue")
            .operations
            .len(),
        1
    );
    let report = world.sync().await;
    assert_eq!(report.pushed.len(), 1);
}

#[tokio::test]
async fn a_wipe_answer_stops_the_sync() {
    let world = World::new().await;
    world.sync().await;
    world.client.transport().wipe.store(true, Ordering::Relaxed);
    assert!(matches!(
        world.client.sync_once(context()).await,
        Err(SyncError::WipeRequired)
    ));
    // Unused fields of the world are part of its setup.
    let _ = (&world.store, world.tenant, world.member_id);
}

/// Waits up to five seconds for `check` to hold, giving the foreground loop
/// time to run.
async fn eventually<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !check().await {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Runs the foreground loop alongside `drive`, stopping it once `drive`
/// returns, and gives back everything the loop observed.
async fn following<F: std::future::Future<Output = ()>>(
    world: &World,
    drive: F,
) -> Vec<SyncReport> {
    let stop = tokio::sync::Notify::new();
    let mut seen = Vec::new();
    let (result, ()) = tokio::join!(
        world
            .client
            .follow(context(), stop.notified(), |report| seen
                .push(report.clone())),
        async {
            drive.await;
            stop.notify_one();
        }
    );
    result.expect("follow");
    seen
}

#[tokio::test]
async fn the_foreground_loop_stores_server_changes_as_they_happen() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let seen = following(&world, async {
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        assert!(world.on_device(ACCOUNT, &acme.public_id).await.is_some());
        world
            .edit(
                &world.member,
                ACCOUNT,
                &acme.public_id,
                json!({"custom:tier": "gold"}),
            )
            .await;
        let late = world
            .create(&world.member, ACCOUNT, json!({"name": "Late"}))
            .await;
        eventually("the edit streams in", || async {
            world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .is_some_and(|record| tier(&record) == Some("gold"))
        })
        .await;
        eventually("the new record streams in", || async {
            world.on_device(ACCOUNT, &late.public_id).await.is_some()
        })
        .await;
    })
    .await;
    assert!(seen[0].resynced, "a sync comes first: {:?}", seen[0]);
    assert!(seen.iter().skip(1).any(|report| report.pulled == 1));
    // The stored position follows the stream.
    let head = world
        .member
        .list_changes(None, Some(1), None)
        .await
        .expect("head")
        .head;
    assert_eq!(
        world
            .device()
            .sync_positions()
            .await
            .expect("positions")
            .pulled,
        Some(head)
    );
}

#[tokio::test]
async fn local_changes_push_after_a_short_pause() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    let seen = following(&world, async {
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        // A burst of edits goes as one request.
        for value in ["silver", "gold", "platinum"] {
            world
                .edit(
                    world.device(),
                    ACCOUNT,
                    &acme.public_id,
                    json!({"custom:tier": value}),
                )
                .await;
            world.client.local_change();
        }
        eventually("the burst reaches the server", || async {
            tier(&world.on_server(ACCOUNT, &acme.public_id).await) == Some("platinum")
        })
        .await;
    })
    .await;
    let requests: usize = seen.iter().map(|report| report.pushed.len()).sum();
    assert_eq!(requests, 1, "{seen:?}");
    assert!(world.device().push_queue().await.expect("queue").is_empty());
}

#[tokio::test]
async fn definitions_announced_on_the_stream_arrive_before_their_records() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    following(&world, async {
        // Let the stream open before definitions move.
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        world
            .admin
            .create_field(ACCOUNT, field("region", FieldType::Text), context())
            .await
            .expect("region");
        world
            .edit(
                &world.member,
                ACCOUNT,
                &acme.public_id,
                json!({"custom:region": "north"}),
            )
            .await;
        eventually("the new field's value is stored", || async {
            world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .is_some_and(|record| record.values.get("custom:region") == Some(&json!("north")))
        })
        .await;
    })
    .await;
    assert_eq!(world.client.transport().streams.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_stream_the_server_ends_resumes_after_a_sync_that_checks_access() {
    let world = World::new().await;
    let lost = world
        .create(&world.member, ACCOUNT, json!({"name": "Lost"}))
        .await;
    world.sync().await;
    *world
        .client
        .transport()
        .stream_lifetime
        .lock()
        .expect("lifetime") = std::time::Duration::from_millis(200);
    let admin_id = world.admin.caller().user_id();
    let seen = following(&world, async {
        world
            .admin
            .change_owner(ACCOUNT, &lost.public_id, admin_id, lost.version, context())
            .await
            .expect("transfer");
        eventually("the reconnect forgets the record", || async {
            world.on_device(ACCOUNT, &lost.public_id).await.is_none()
        })
        .await;
    })
    .await;
    assert!(world.client.transport().streams.load(Ordering::Relaxed) >= 2);
    assert!(seen.iter().any(|report| report.revoked == 1), "{seen:?}");
}

#[tokio::test]
async fn an_expired_stream_position_reads_every_record_again() {
    let world = World::new().await;
    world.sync().await;
    let late = world
        .create(&world.member, ACCOUNT, json!({"name": "Late"}))
        .await;
    world
        .client
        .transport()
        .expire
        .store(true, Ordering::Relaxed);
    let seen = following(&world, async {
        eventually("the record arrives", || async {
            world.on_device(ACCOUNT, &late.public_id).await.is_some()
        })
        .await;
    })
    .await;
    assert!(seen.iter().any(|report| report.resynced), "{seen:?}");
}

#[tokio::test]
async fn a_background_wake_syncs_within_its_budget() {
    let world = World::new().await;
    world.sync().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    assert!(matches!(
        world
            .client
            .wake(context(), std::time::Duration::ZERO)
            .await,
        Err(SyncError::OutOfTime)
    ));
    let report = world
        .client
        .wake(context(), std::time::Duration::from_secs(10))
        .await
        .expect("wake");
    assert_eq!(report.pulled, 1);
    assert!(world.on_device(ACCOUNT, &acme.public_id).await.is_some());
}

#[tokio::test]
async fn a_background_wake_never_cuts_off_the_foreground_loop() {
    let world =
        World::build(|client| client.with_renew_every(std::time::Duration::from_millis(50))).await;
    world.sync().await;
    following(&world, async {
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        // A push wakes the app while the loop still follows; the server stops
        // answering, so the wake runs out of time while the loop's renewals
        // come due.
        world.client.transport().hang.store(true, Ordering::Relaxed);
        let woke = world
            .client
            .wake(context(), std::time::Duration::from_millis(300))
            .await;
        assert!(matches!(woke, Err(SyncError::OutOfTime)), "{woke:?}");
        world
            .client
            .transport()
            .hang
            .store(false, Ordering::Relaxed);
        // The loop waited out the wake rather than inheriting its deadline.
        let late = world
            .create(&world.member, ACCOUNT, json!({"name": "Late"}))
            .await;
        eventually("the loop still follows", || async {
            world.on_device(ACCOUNT, &late.public_id).await.is_some()
        })
        .await;
    })
    .await;
}

#[tokio::test]
async fn waiting_for_the_foreground_loop_spends_the_wake_budget() {
    let world =
        World::build(|client| client.with_renew_every(std::time::Duration::from_millis(50))).await;
    world.sync().await;
    following(&world, async {
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        // The loop's next renewal takes 800 ms on a slow connection.
        *world.client.transport().slow.lock().expect("lock") =
            std::time::Duration::from_millis(800);
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let started = tokio::time::Instant::now();
        let woke = world
            .client
            .wake(context(), std::time::Duration::from_millis(200))
            .await;
        assert!(matches!(woke, Err(SyncError::OutOfTime)), "{woke:?}");
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "the wake kept to its budget: {:?}",
            started.elapsed()
        );
        *world.client.transport().slow.lock().expect("lock") = std::time::Duration::ZERO;
    })
    .await;
}

#[tokio::test]
async fn a_background_sync_the_app_drops_leaves_no_budget_behind() {
    let world = World::new().await;
    world.sync().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    // The server stops answering; the app gives up on the wake before its
    // own budget runs out, dropping it mid-request.
    world.client.transport().hang.store(true, Ordering::Relaxed);
    let dropped = tokio::time::timeout(
        std::time::Duration::from_millis(100),
        world
            .client
            .wake(context(), std::time::Duration::from_millis(200)),
    )
    .await;
    assert!(dropped.is_err(), "the wake was still waiting");
    world
        .client
        .transport()
        .hang
        .store(false, Ordering::Relaxed);
    // Past the dropped wake's deadline, an ordinary sync has no budget.
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    let report = world.sync().await;
    assert_eq!(report.pulled, 1);
    assert!(world.on_device(ACCOUNT, &acme.public_id).await.is_some());
}

#[tokio::test]
async fn the_server_rules_reach_the_device_and_apply_offline() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    world
        .admin
        .create_validation_rule(
            ACCOUNT,
            CreateValidationRule {
                name: "tier_known".into(),
                description: None,
                condition: "custom:tier = \"unknown\"".into(),
                message: "Choose a tier".into(),
                error_field: Some("custom:tier".into()),
                active: Some(true),
            },
            context(),
        )
        .await
        .expect("rule");
    let report = world.sync().await;
    assert_eq!(
        report.definitions.expect("definitions moved").rules,
        vec!["custom:account.tier_known"]
    );
    // The member's offline edit is refused on the device, before any push.
    let current = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    let refused = world
        .device()
        .update_record(
            ACCOUNT,
            &acme.public_id,
            current.version,
            &body(json!({"custom:tier": "unknown"})),
            context(),
        )
        .await
        .expect_err("the rule applies offline");
    let ObjectError::Validation(issues) = refused else {
        panic!("expected the rule's issue: {refused:?}");
    };
    assert_eq!(issues[0].code, "records.validation_rule");
    assert_eq!(issues[0].detail, "Choose a tier");
    assert!(world.device().push_queue().await.expect("queue").is_empty());
}

#[tokio::test]
async fn a_device_offline_past_its_limit_locks_until_it_reaches_the_server() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world
        .device()
        .set_offline_limit(3_600)
        .await
        .expect("limit");
    world.sync().await;
    let lease = world.device().lease().await.expect("lease");
    assert!(
        lease.last_contact_at.is_some() && !lease.locked,
        "{lease:?}"
    );

    // Offline past the limit: the member can no longer read the replica.
    // The last contact is set two hours back rather than waited out, so the
    // syncs below have the whole hour to finish however busy the machine.
    world.client.transport().down.store(true, Ordering::Relaxed);
    world
        .device()
        .record_contact_at(chrono::Utc::now() - chrono::Duration::hours(2))
        .await
        .expect("contact two hours ago");
    assert!(matches!(
        world
            .device()
            .get_record(ACCOUNT, &acme.public_id, false)
            .await,
        Err(ObjectError::Conflict("sync.lease_expired"))
    ));
    assert!(matches!(
        world.client.sync_once(context()).await,
        Err(SyncError::Transport(_))
    ));
    assert!(world.device().lease().await.expect("lease").locked);

    // The next sync that reaches the server unlocks it, even in the
    // background.
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world
        .client
        .wake(context(), std::time::Duration::from_secs(10))
        .await
        .expect("wake");
    assert!(!world.device().lease().await.expect("lease").locked);
    assert!(world.on_device(ACCOUNT, &acme.public_id).await.is_some());
}

#[tokio::test]
async fn a_connected_device_renews_its_lease_while_the_stream_stays_open() {
    let world =
        World::build(|client| client.with_renew_every(std::time::Duration::from_millis(200))).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    // A one-second limit, shorter than the stream stays open: renewing every
    // 200 ms keeps the replica readable throughout.
    world.device().set_offline_limit(1).await.expect("limit");
    following(&world, async {
        eventually("the first sync", || async {
            world.on_device(ACCOUNT, &acme.public_id).await.is_some()
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(1_600)).await;
        assert!(
            world.on_device(ACCOUNT, &acme.public_id).await.is_some(),
            "the lease was renewed while connected"
        );
    })
    .await;
    assert!(!world.device().lease().await.expect("lease").locked);
}

#[tokio::test]
async fn the_members_appearance_follows_them_to_the_device_and_back() {
    let world = World::new().await;
    let transport = world.client.transport();
    let choice = |theme: Option<&str>, mode: &str| MemberAppearanceChoice {
        theme: theme.map(str::to_owned),
        mode: mode.to_owned(),
    };
    let kept = |theme: Option<&str>, mode: &str, pending: bool| {
        Some(ReplicaAppearance {
            choice: choice(theme, mode),
            pending,
        })
    };

    // Nothing chosen anywhere.
    world.sync().await;
    assert_eq!(
        world.device().replica_appearance().await.expect("read"),
        None
    );

    // Chosen in a browser: the next sync takes it.
    *transport.appearance.lock().expect("appearance") =
        Some(choice(Some("platform.themes:tuga"), "dark"));
    world.sync().await;
    assert_eq!(
        world.device().replica_appearance().await.expect("read"),
        kept(Some("platform.themes:tuga"), "dark", false)
    );

    // Chosen on the device: kept here at once, waiting to be sent.
    let chosen = world
        .device()
        .choose_appearance(choice(None, "light"))
        .await
        .expect("choose");
    assert_eq!(Some(chosen), kept(None, "light", true));
    // The next sync sends it, and the server's older copy does not replace it.
    world.sync().await;
    assert_eq!(
        *transport.appearance.lock().expect("appearance"),
        Some(choice(None, "light"))
    );
    assert_eq!(
        world.device().replica_appearance().await.expect("read"),
        kept(None, "light", false)
    );

    // A bad choice is refused and keeps nothing.
    for bad in [
        choice(Some("tuga;color:red"), "dark"),
        choice(None, "sepia"),
    ] {
        match world.device().choose_appearance(bad.clone()).await {
            Err(ObjectError::Validation(issues)) => {
                assert_eq!(issues[0].code, "appearance.invalid", "{bad:?}");
            }
            other => panic!("{bad:?}: {other:?}"),
        }
    }
    assert_eq!(
        world.device().replica_appearance().await.expect("read"),
        kept(None, "light", false)
    );

    // Offline, a choice waits; it is sent once the device is back.
    transport.down.store(true, Ordering::Relaxed);
    world
        .device()
        .choose_appearance(choice(Some("original"), "system"))
        .await
        .expect("choose offline");
    assert!(world.client.sync_once(context()).await.is_err());
    transport.down.store(false, Ordering::Relaxed);
    world.sync().await;
    assert_eq!(
        *transport.appearance.lock().expect("appearance"),
        Some(choice(Some("original"), "system"))
    );
    assert_eq!(
        world.device().replica_appearance().await.expect("read"),
        kept(Some("original"), "system", false)
    );

    // A server without the route: the sync goes on, and a choice keeps waiting.
    transport.no_appearance.store(true, Ordering::Relaxed);
    world
        .device()
        .choose_appearance(choice(None, "dark"))
        .await
        .expect("choose");
    world.sync().await;
    assert_eq!(
        world.device().replica_appearance().await.expect("read"),
        kept(None, "dark", true)
    );

    // Only a replica keeps one.
    assert!(matches!(
        world.admin.replica_appearance().await,
        Err(ObjectError::PermissionDenied)
    ));
}

#[tokio::test]
async fn every_sync_takes_the_member_directory() {
    let world = World::new().await;
    let report = world.sync().await;
    assert_eq!(report.directory, Some((1, 1)), "{report:?}");
    let directory = world.device().directory().await.expect("directory");
    assert_eq!(directory.members[&world.member_id], "Ada Lovelace");
    assert_eq!(directory.roles[&world.role], "Sales");

    // Members and roles change without the metadata version moving; the
    // next sync replaces the directory whole.
    let colleague = Uuid::now_v7();
    {
        let transport = world.client.transport();
        let mut held = transport.directory.lock().expect("directory");
        held.members.insert(colleague, "Charles Babbage".to_owned());
        held.roles.insert(world.role, "Field sales".to_owned());
        held.members.remove(&world.member_id);
    }
    let again = world.sync().await;
    assert!(again.definitions.is_none(), "{again:?}");
    let directory = world.device().directory().await.expect("directory");
    assert_eq!(
        directory.members,
        BTreeMap::from([(colleague, "Charles Babbage".to_owned())])
    );
    assert_eq!(directory.roles[&world.role], "Field sales");

    // Only a replica keeps a directory.
    assert!(matches!(
        world.member.directory().await,
        Err(ObjectError::PermissionDenied)
    ));
}

/// Records the marks a client gives, for the battery reports.
#[derive(Default)]
struct Marks(std::sync::Mutex<Vec<(bool, &'static str, u64)>>);

impl StepMarks for Marks {
    fn begin(&self, step: SyncStep) -> u64 {
        let mut marks = self.0.lock().expect("marks");
        let id = marks.len() as u64;
        marks.push((true, step.name(), id));
        id
    }

    fn end(&self, step: SyncStep, mark: u64) {
        self.0
            .lock()
            .expect("marks")
            .push((false, step.name(), mark));
    }
}

impl Marks {
    /// Each step's name, once per begin that was ended with its id.
    fn completed(&self) -> Vec<&'static str> {
        let marks = self.0.lock().expect("marks");
        marks
            .iter()
            .filter(|(begin, _, _)| *begin)
            .filter(|(_, name, id)| {
                marks
                    .iter()
                    .any(|(begin, ended, mark)| !begin && ended == name && mark == id)
            })
            .map(|(_, name, _)| *name)
            .collect()
    }
}

#[tokio::test]
async fn each_sync_step_is_marked_while_it_runs() {
    let marks = Arc::new(Marks::default());
    let given: Arc<dyn StepMarks> = marks.clone();
    let world = World::build(move |client| client.with_marks(given)).await;
    world.sync().await;
    assert_eq!(marks.completed(), vec!["sync_catch_up"]);

    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    following(&world, async {
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        world
            .edit(
                world.device(),
                ACCOUNT,
                &acme.public_id,
                json!({"custom:tier": "gold"}),
            )
            .await;
        world.client.local_change();
        eventually("the edit reaches the server", || async {
            tier(&world.on_server(ACCOUNT, &acme.public_id).await) == Some("gold")
        })
        .await;
    })
    .await;
    let completed = marks.completed();
    assert!(completed.contains(&"sync_push"), "{completed:?}");

    world
        .client
        .wake(context(), std::time::Duration::from_secs(10))
        .await
        .expect("wake");
    assert_eq!(marks.completed().last(), Some(&"sync_wake"));
    // Every mark begun was ended.
    let all = marks.0.lock().expect("marks");
    let begun = all.iter().filter(|(begin, _, _)| *begin).count();
    assert_eq!(begun * 2, all.len(), "{all:?}");
}

/// A choice made on a device that is online goes with the next push, not
/// the next full sync (review on #428).
#[tokio::test]
async fn a_choice_made_while_following_goes_with_the_next_push() {
    let world = World::new().await;
    world.sync().await;
    let choice = MemberAppearanceChoice {
        theme: Some("platform.themes:tuga".to_owned()),
        mode: "dark".to_owned(),
    };
    following(&world, async {
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        world
            .device()
            .choose_appearance(choice.clone())
            .await
            .expect("choose");
        world.client.local_change();
        eventually("the choice reaches the server", || async {
            *world
                .client
                .transport()
                .appearance
                .lock()
                .expect("appearance")
                == Some(choice.clone())
        })
        .await;
        eventually("the choice is no longer pending", || async {
            world
                .device()
                .replica_appearance()
                .await
                .expect("read")
                .is_some_and(|kept| !kept.pending)
        })
        .await;
    })
    .await;
    // Still only the one stream: no full sync carried it.
    assert_eq!(world.client.transport().streams.load(Ordering::Relaxed), 1);
}

/// An administrator who may change each workspace setting.
fn settings_admin(world: &World) -> ObjectService {
    ObjectService::new(
        world.store.clone(),
        caller(
            world.tenant,
            world.admin.caller().user_id(),
            &[
                OBJECTS_MANAGE_PERMISSION,
                WORKSPACE_SETTINGS_MANAGE_PERMISSION,
                MAPS_SETTINGS_MANAGE_PERMISSION,
                CONTACTS_EXPORT_MANAGE_PERMISSION,
            ],
            &[],
        ),
    )
}

/// The workspace's settings, changed on the server by an administrator who
/// may change each of them.
async fn change_settings(world: &World, change: Value) -> WorkspaceSettings {
    let settings_admin = settings_admin(world);
    let version = settings_admin
        .workspace_settings()
        .await
        .expect("settings")
        .version;
    let mut change = change;
    change["expected_version"] = json!(version);
    settings_admin
        .update_workspace_settings(serde_json::from_value(change).expect("change"), context())
        .await
        .expect("changed")
}

#[tokio::test]
async fn a_time_zone_changed_on_the_server_reaches_the_device() {
    let world = World::new().await;
    world.sync().await;
    assert_eq!(
        world
            .device()
            .workspace_settings()
            .await
            .expect("read")
            .time_zone,
        None
    );

    change_settings(&world, json!({"time_zone": "Pacific/Auckland"})).await;
    world.sync().await;
    let read = world.device().workspace_settings().await.expect("read");
    assert_eq!(read.time_zone.as_deref(), Some("Pacific/Auckland"));
    assert_eq!(read.zone().name(), "Pacific/Auckland");
}

#[tokio::test]
async fn every_workspace_setting_reaches_the_device_once_per_change() {
    let world = World::new().await;
    // The server's default: nothing is sent, and the device reads the
    // default.
    world.sync().await;
    assert_eq!(
        world
            .client
            .transport()
            .settings_sent
            .load(Ordering::Relaxed),
        0
    );
    assert_eq!(
        world.device().workspace_settings().await.expect("read"),
        WorkspaceSettings::default()
    );

    let changed = change_settings(
        &world,
        json!({
            "time_zone": "Europe/Lisbon",
            "default_theme": "platform.themes:tuga",
            "address_lookup": {"ios": false, "web": true},
            "contacts_export_ios": true,
        }),
    )
    .await;
    let report = world.sync().await;
    assert_eq!(report.workspace_settings, Some(changed.version));
    let read = world.device().workspace_settings().await.expect("read");
    assert_eq!(read.time_zone.as_deref(), Some("Europe/Lisbon"));
    assert_eq!(read.default_theme.as_deref(), Some("platform.themes:tuga"));
    assert!(!read.address_lookup.on("ios"));
    assert!(read.address_lookup.on("android"));
    assert!(read.address_lookup.on("web"));
    assert!(read.contacts_export_ios);
    assert_eq!(read.version, changed.version);
    assert_eq!(read.updated_by, changed.updated_by);
    // Workspace-wide, from the server's copy: every setting the server
    // holds, as the server holds it.
    assert_eq!(
        WorkspaceSettings {
            updated_at: None,
            ..read.clone()
        },
        WorkspaceSettings {
            updated_at: None,
            ..changed.clone()
        }
    );
    assert_eq!(
        world
            .client
            .transport()
            .settings_sent
            .load(Ordering::Relaxed),
        1
    );

    // An unchanged version: nothing is sent again, nothing is written.
    let report = world.sync().await;
    assert_eq!(report.workspace_settings, None);
    assert_eq!(
        world
            .client
            .transport()
            .settings_sent
            .load(Ordering::Relaxed),
        1
    );
    assert_eq!(
        world.device().workspace_settings().await.expect("read"),
        read
    );

    // A change back to the defaults reaches the device too.
    let reset = change_settings(
        &world,
        json!({
            "time_zone": null,
            "default_theme": null,
            "address_lookup": null,
            "contacts_export_ios": null,
        }),
    )
    .await;
    let report = world.sync().await;
    assert_eq!(report.workspace_settings, Some(reset.version));
    let read = world.device().workspace_settings().await.expect("read");
    assert_eq!(
        (
            read.time_zone,
            read.default_theme,
            read.address_lookup,
            read.contacts_export_ios
        ),
        (None, None, AddressLookup::default(), false)
    );
}

#[tokio::test]
async fn workspace_settings_changed_while_the_stream_is_open_arrive() {
    let world = World::new().await;
    world.sync().await;
    following(&world, async {
        // Let the stream open before the settings change.
        eventually("the stream opens", || async {
            world.client.transport().streams.load(Ordering::Relaxed) == 1
        })
        .await;
        change_settings(&world, json!({"time_zone": "Asia/Tokyo"})).await;
        eventually("the time zone on the device", || async {
            world
                .device()
                .workspace_settings()
                .await
                .expect("read")
                .time_zone
                .as_deref()
                == Some("Asia/Tokyo")
        })
        .await;
    })
    .await;
    // Taken from the stream, not by a sync that reopened it.
    assert_eq!(world.client.transport().streams.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_server_that_sends_no_settings_leaves_the_defaults() {
    let world = World::new().await;
    world
        .client
        .transport()
        .no_settings
        .store(true, Ordering::Relaxed);
    change_settings(&world, json!({"time_zone": "Europe/Lisbon"})).await;
    let report = world.sync().await;
    assert_eq!(report.workspace_settings, None);
    assert_eq!(
        world.device().workspace_settings().await.expect("read"),
        WorkspaceSettings::default()
    );
}

#[tokio::test]
async fn a_synced_device_never_changes_the_workspace_settings_itself() {
    let world = World::new().await;
    change_settings(&world, json!({"time_zone": "Europe/Lisbon"})).await;
    world.sync().await;
    let held = world.device().workspace_settings().await.expect("read");

    // Even a device engine whose member holds every permission refuses.
    let device = ObjectService::new(
        world.store.clone(),
        caller(
            world.device().caller().tenant_id(),
            world.member_id,
            &[
                OBJECTS_MANAGE_PERMISSION,
                WORKSPACE_SETTINGS_MANAGE_PERMISSION,
                MAPS_SETTINGS_MANAGE_PERMISSION,
            ],
            &[],
        ),
    )
    .with_replica();
    let refused = device
        .update_workspace_settings(
            serde_json::from_value(json!({
                "time_zone": "Asia/Tokyo",
                "expected_version": held.version,
            }))
            .expect("change"),
            context(),
        )
        .await;
    assert!(
        matches!(refused, Err(ObjectError::PermissionDenied)),
        "{refused:?}"
    );
    assert_eq!(
        world.device().workspace_settings().await.expect("read"),
        held
    );
    // And the server's engine never takes settings as a replica does.
    assert!(matches!(
        world.admin.apply_remote_workspace_settings(&held).await,
        Err(ObjectError::PermissionDenied)
    ));
}

#[tokio::test]
async fn settings_the_server_would_refuse_are_taken_as_their_defaults() {
    let world = World::new().await;
    let odd = WorkspaceSettings {
        time_zone: Some("Mars/Olympus".to_owned()),
        default_theme: Some("tuga;color:red".to_owned()),
        address_lookup: AddressLookup {
            ios: Some(false),
            ..AddressLookup::default()
        },
        version: 2,
        ..WorkspaceSettings::default()
    };
    assert!(world
        .device()
        .apply_remote_workspace_settings(&odd)
        .await
        .expect("taken"));
    let read = world.device().workspace_settings().await.expect("read");
    assert_eq!((read.time_zone, read.default_theme), (None, None));
    assert_eq!(read.address_lookup.ios, Some(false));
    assert_eq!(read.version, 2);
    // The same version again writes nothing.
    assert!(!world
        .device()
        .apply_remote_workspace_settings(&odd)
        .await
        .expect("unchanged"));
}

/// Settings changed after the sync took them, but before its pull records
/// the metadata version they moved, still reach the device in that sync:
/// the stream that follows opens past that version and would never
/// announce it again.
#[tokio::test]
async fn settings_changed_during_a_sync_are_taken_before_its_version_is_recorded() {
    let world = World::new().await;
    world.sync().await;
    *world
        .client
        .transport()
        .settings_during_sync
        .lock()
        .expect("hook") = Some((settings_admin(&world), json!({"time_zone": "Asia/Tokyo"})));
    world.sync().await;
    let server = world.admin.workspace_settings().await.expect("server");
    assert_eq!(server.time_zone.as_deref(), Some("Asia/Tokyo"));
    // The sync recorded the version the change moved as taken.
    let probe = world
        .client
        .transport()
        .changes(None, 1)
        .await
        .expect("probe");
    let positions = world.device().sync_positions().await.expect("positions");
    assert_eq!(positions.metadata_version, Some(probe.metadata_version));
    let read = world.device().workspace_settings().await.expect("read");
    assert_eq!(read.time_zone.as_deref(), Some("Asia/Tokyo"));
    assert_eq!(read.version, server.version);
}

/// A server restored to an older copy of the settings: the device takes
/// whichever version the server holds, older ones included.
#[tokio::test]
async fn the_device_takes_an_older_version_of_the_settings_too() {
    let world = World::new().await;
    let at = |version: i64, zone: &str| WorkspaceSettings {
        time_zone: Some(zone.to_owned()),
        version,
        ..WorkspaceSettings::default()
    };
    let device = world.device();
    assert!(device
        .apply_remote_workspace_settings(&at(5, "Asia/Tokyo"))
        .await
        .expect("newer"));
    assert!(device
        .apply_remote_workspace_settings(&at(3, "Europe/Lisbon"))
        .await
        .expect("older"));
    let read = device.workspace_settings().await.expect("read");
    assert_eq!(
        (read.time_zone.as_deref(), read.version),
        (Some("Europe/Lisbon"), 3)
    );
}

/// The server's audit entries of saves to the phone's Contacts, as
/// `(target, metadata)`.
async fn contacts_exports_audited(world: &World) -> Vec<(String, Value)> {
    let pool = world.databases.pool(world.tenant).await.expect("pool");
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT target, metadata FROM audit_log \
         WHERE action = 'records.record.exported_to_device_contacts' ORDER BY occurred_at",
    )
    .fetch_all(&pool)
    .await
    .expect("audit");
    rows.into_iter()
        .map(|(target, metadata)| (target, serde_json::from_str(&metadata).expect("metadata")))
        .collect()
}

/// The number of saves to Contacts the device keeps for the next sync.
async fn exports_waiting(world: &World) -> usize {
    world
        .device()
        .device_contacts_exports()
        .await
        .expect("queue")
        .len()
}

/// The device saved a record's person to the phone's Contacts.
async fn export(world: &World, id: &str) {
    world
        .device()
        .record_device_contacts_export(ACCOUNT, id, None, None, context())
        .await
        .expect("kept");
}

#[tokio::test]
async fn a_save_to_contacts_is_kept_offline_and_audited_at_the_next_sync() {
    let world = World::new().await;
    change_settings(&world, json!({"contacts_export_ios": true})).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme Lda", "custom:tier": "gold"}),
        )
        .await;
    world.sync().await;

    // Offline: the save waits on the device, with no values.
    world.client.transport().down.store(true, Ordering::Relaxed);
    world
        .device()
        .record_device_contacts_export(ACCOUNT, &acme.public_id, None, None, context())
        .await
        .expect("kept");
    let waiting = world
        .device()
        .device_contacts_exports()
        .await
        .expect("queue");
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        (waiting[0].object.as_str(), waiting[0].record.as_str()),
        (ACCOUNT, acme.public_id.as_str())
    );
    assert!(world.client.sync_once(context()).await.is_err());
    assert_eq!(
        world
            .device()
            .device_contacts_exports()
            .await
            .expect("queue")
            .len(),
        1,
        "a failed sync keeps it"
    );
    assert!(contacts_exports_audited(&world).await.is_empty());

    // Online again: the server records it once, and the device forgets it.
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world.sync().await;
    assert!(world
        .device()
        .device_contacts_exports()
        .await
        .expect("queue")
        .is_empty());
    let audited = contacts_exports_audited(&world).await;
    assert_eq!(audited.len(), 1, "{audited:?}");
    assert_eq!(audited[0].0, format!("record:{}", acme.public_id));
    let text = audited[0].1.to_string();
    assert!(
        !text.contains("Acme") && !text.contains("gold"),
        "no values: {text}"
    );
    assert_eq!(audited[0].1["object"], json!(ACCOUNT));
    world.sync().await;
    assert_eq!(contacts_exports_audited(&world).await.len(), 1, "only once");

    // The device does not check the record again: the shell did before
    // the screen opened, and the contact is saved. One the server does
    // not have is answered alike and nothing is recorded.
    export(&world, "no-such-record").await;
    assert_eq!(exports_waiting(&world).await, 1);
    world.sync().await;
    assert_eq!(exports_waiting(&world).await, 0);
    assert_eq!(contacts_exports_audited(&world).await.len(), 1);
}

#[tokio::test]
async fn a_save_for_a_record_made_offline_is_audited_once_the_record_arrives() {
    let world = World::new().await;
    change_settings(&world, json!({"contacts_export_ios": true})).await;
    world.sync().await;

    world.client.transport().down.store(true, Ordering::Relaxed);
    let made = world
        .create(world.device(), ACCOUNT, json!({"name": "Made offline"}))
        .await;
    export(&world, &made.public_id).await;
    // Not ready while the server does not have the record.
    assert_eq!(exports_waiting(&world).await, 0);
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world.sync().await;

    assert_eq!(
        world.on_server(ACCOUNT, &made.public_id).await.public_id,
        made.public_id
    );
    assert_eq!(exports_waiting(&world).await, 0);
    let audited = contacts_exports_audited(&world).await;
    assert_eq!(audited.len(), 1, "{audited:?}");
    assert_eq!(audited[0].0, format!("record:{}", made.public_id));
}

#[tokio::test]
async fn a_save_whose_record_the_server_refused_waits_for_it() {
    let world = World::new().await;
    change_settings(&world, json!({"contacts_export_ios": true})).await;
    world.sync().await;
    // The server refuses this create: a rule the device does not know yet.
    world.client.transport().down.store(true, Ordering::Relaxed);
    let made = world
        .create(
            world.device(),
            ACCOUNT,
            json!({"name": "Refused", "custom:tier": "unknown"}),
        )
        .await;
    export(&world, &made.public_id).await;
    world
        .admin
        .create_validation_rule(
            ACCOUNT,
            CreateValidationRule {
                name: "tier_known".into(),
                description: None,
                condition: "custom:tier = \"unknown\"".into(),
                message: "Choose a tier".into(),
                error_field: None,
                active: Some(true),
            },
            context(),
        )
        .await
        .expect("rule");
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    let report = world.sync().await;
    assert!(
        report.pushed.iter().any(|taken| !taken.failed.is_empty()),
        "{report:?}"
    );
    // Kept on the device, and nothing recorded, until the record goes.
    let waiting = world
        .device()
        .device_contacts_exports()
        .await
        .expect("queue");
    assert!(waiting.is_empty());
    assert!(contacts_exports_audited(&world).await.is_empty());
    let pool = world
        .databases
        .pool(world.device().caller().tenant_id())
        .await
        .expect("pool");
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM replica_device_contacts_exports")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(kept, 1);
}

#[tokio::test]
async fn a_failing_audit_send_does_not_hold_back_the_records() {
    let world = World::new().await;
    change_settings(&world, json!({"contacts_export_ios": true})).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Lda"}))
        .await;
    world.sync().await;
    export(&world, &acme.public_id).await;
    world
        .edit(
            world.device(),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    world
        .client
        .transport()
        .exports_fail
        .store(true, Ordering::Relaxed);

    // The sync succeeds, the edit reaches the server, and the save waits.
    world.sync().await;
    assert_eq!(
        world.on_server(ACCOUNT, &acme.public_id).await.values["custom:tier"],
        json!("gold")
    );
    assert_eq!(exports_waiting(&world).await, 1);
    assert!(contacts_exports_audited(&world).await.is_empty());

    world
        .client
        .transport()
        .exports_fail
        .store(false, Ordering::Relaxed);
    world.sync().await;
    assert_eq!(exports_waiting(&world).await, 0);
    assert_eq!(contacts_exports_audited(&world).await.len(), 1);
}

#[tokio::test]
async fn done_after_the_record_left_the_replica_is_still_kept() {
    let world = World::new().await;
    change_settings(&world, json!({"contacts_export_ios": true})).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Lda"}))
        .await;
    world.sync().await;
    // Deleted on the device while the New Contact screen was open.
    let current = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("on device");
    world
        .device()
        .delete_record(ACCOUNT, &acme.public_id, current.version, context())
        .await
        .expect("deleted");
    export(&world, &acme.public_id).await;
    assert_eq!(exports_waiting(&world).await, 1);
    world.sync().await;
    assert_eq!(exports_waiting(&world).await, 0);
    assert_eq!(contacts_exports_audited(&world).await.len(), 1);
}

#[tokio::test]
async fn saves_wait_while_the_workspace_does_not_allow_them() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Lda"}))
        .await;
    world.sync().await;
    export(&world, &acme.public_id).await;
    // Off on the server and never on since: refused, kept on the device.
    world.sync().await;
    assert_eq!(exports_waiting(&world).await, 1);
    assert!(contacts_exports_audited(&world).await.is_empty());
}

#[tokio::test]
async fn a_full_queue_of_saves_still_keeps_the_next_one() {
    use platform_objects::device_exports::QUEUED_MAX;
    let world = World::new().await;
    world.sync().await;
    let tenant = world.device().caller().tenant_id();
    let pool = world.databases.pool(tenant).await.expect("pool");
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2) \
         INSERT INTO replica_device_contacts_exports (tenant_id, id, object, record, exported_at) \
         SELECT ?1, printf('00000000-0000-7000-8000-%012d', i), 'custom:account', 'r' || i, \
                '2026-12-01T10:00:00.000000Z' FROM n",
    )
    .bind(tenant.to_string())
    .bind(i64::try_from(QUEUED_MAX).expect("max"))
    .execute(&pool)
    .await
    .expect("filled");
    export(&world, "one-more").await;
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM replica_device_contacts_exports")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(kept, i64::try_from(QUEUED_MAX).expect("max") + 1);
}

/// A visit reassigned while the member was offline, with notes they had
/// not sent (ADR 0041 §8): it leaves the device, and the notes stay as
/// their draft, holding only what they typed.
async fn reassigned_with_unsent_notes(world: &World) -> Record {
    let visit = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Visit at Rua Augusta 12", "custom:tier": "gold"}),
        )
        .await;
    world.sync().await;
    // The office reassigns it and renames it; under a private sharing
    // model the member can no longer read it.
    let admin_id = world.admin.caller().user_id();
    let renamed = world
        .edit(
            &world.admin,
            ACCOUNT,
            &visit.public_id,
            json!({"name": "Office only: renamed visit"}),
        )
        .await;
    world
        .admin
        .change_owner(
            ACCOUNT,
            &visit.public_id,
            admin_id,
            renamed.version,
            context(),
        )
        .await
        .expect("reassign");
    // Offline, the member writes notes on the copy the device still holds.
    world
        .edit(
            world.device(),
            ACCOUNT,
            &visit.public_id,
            json!({"custom:notes": "Gate code 4411; client wants a call first"}),
        )
        .await;
    world.client.reconnected();
    let report = world.sync().await;
    assert_eq!(report.revoked, 1, "{report:?}");
    visit
}

#[tokio::test]
async fn a_visit_that_leaves_keeps_its_unsent_notes_as_a_draft() {
    let world = World::new().await;
    let visit = reassigned_with_unsent_notes(&world).await;
    assert!(
        world.on_device(ACCOUNT, &visit.public_id).await.is_none(),
        "the record leaves the replica"
    );
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    let draft = &drafts[0];
    assert_eq!(draft.kind, KEPT_DRAFT_KIND);
    assert_eq!(draft.object, ACCOUNT);
    assert_eq!(
        draft.key,
        format!(r#"["kept","{ACCOUNT}","{}"]"#, visit.public_id)
    );
    let kept = &draft.document["kept"]["values"];
    assert_eq!(
        kept["custom:notes"]["value"],
        "Gate code 4411; client wants a call first"
    );
    // Only the member's own edit: no name, no tier, no start value, and
    // nothing the server holds that the member can no longer read.
    assert_eq!(kept.as_object().map(Map::len), Some(1), "{kept}");
    let text = draft.document.to_string();
    for server_value in ["Office only", "Rua Augusta", "gold"] {
        assert!(!text.contains(server_value), "{server_value} in {text}");
    }
    assert!(draft.document.get("record").is_none());
    assert_eq!(draft.document["fields"], json!({}));
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!(notices.kept, 1);
    // Nothing of it pushes, and the server's record is untouched.
    assert!(world.device().push_queue().await.expect("queue").is_empty());
    let on_server = world.on_server(ACCOUNT, &visit.public_id).await;
    assert!(on_server
        .values
        .get("custom:notes")
        .is_none_or(Value::is_null));
    // The member may discard it.
    world
        .device()
        .delete_local_draft(draft.id)
        .await
        .expect("discard");
    assert!(world
        .device()
        .local_drafts()
        .await
        .expect("drafts")
        .is_empty());
}

#[tokio::test]
async fn a_record_lost_without_unsent_edits_keeps_no_draft() {
    let world = World::new().await;
    let lost = world
        .create(&world.member, ACCOUNT, json!({"name": "Lost"}))
        .await;
    world.sync().await;
    let admin_id = world.admin.caller().user_id();
    world
        .admin
        .change_owner(ACCOUNT, &lost.public_id, admin_id, lost.version, context())
        .await
        .expect("transfer");
    world.client.reconnected();
    assert_eq!(world.sync().await.revoked, 1);
    assert!(world
        .device()
        .local_drafts()
        .await
        .expect("drafts")
        .is_empty());
}

#[tokio::test]
async fn kept_drafts_expire_with_the_workspaces_setting_after_a_sync() {
    let world = World::new().await;
    reassigned_with_unsent_notes(&world).await;
    // The office shortens the expiry; the device takes it at the next sync.
    world
        .admin
        .update_draft_settings(
            serde_json::from_value(json!({"expiry_days": 1, "expected_version": 0}))
                .expect("change"),
            context(),
        )
        .await
        .expect("expiry");
    let report = world.sync().await;
    assert_eq!(report.drafts_expired, 0, "kept a moment ago");
    assert_eq!(
        world
            .device()
            .draft_settings()
            .await
            .expect("settings")
            .expiry_days,
        1
    );
    let tomorrow = chrono::Utc::now() + chrono::Duration::days(1);
    assert_eq!(
        world
            .device()
            .sweep_local_drafts_at(tomorrow)
            .await
            .expect("sweep"),
        1
    );
    assert!(world
        .device()
        .local_drafts()
        .await
        .expect("drafts")
        .is_empty());
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!((notices.expired, notices.kept), (1, 1));
    // Acknowledging what was shown resets only that.
    let left = world
        .device()
        .acknowledge_local_draft_notices(LocalDraftNotices {
            expired: 1,
            kept: 0,
        })
        .await
        .expect("acknowledge");
    assert_eq!((left.expired, left.kept), (0, 1));
}

/// A form draft as the web shell writes one.
fn form_draft(key: &str, kind: &str, object: &str, document: Value) -> PutLocalDraft {
    serde_json::from_value(json!({
        "key": key, "kind": kind, "object": object, "document": document,
        "expected_revision": 0, "writer": "tab-a",
    }))
    .expect("draft")
}

/// Reassigns `record` to the administrator, so it leaves the member's
/// device at the next sync.
async fn reassign(world: &World, object: &str, record: &str) {
    let version = world.on_server(object, record).await.version;
    let admin_id = world.admin.caller().user_id();
    world
        .admin
        .change_owner(object, record, admin_id, version, context())
        .await
        .expect("reassign");
}

#[tokio::test]
async fn a_kept_draft_never_holds_a_composed_name_or_the_servers_values() {
    let world = World::new().await;
    for name in ["first", "last"] {
        world
            .admin
            .create_field(CONTACT, field(name, FieldType::Text), context())
            .await
            .expect("field");
    }
    let version = world
        .admin
        .describe(CONTACT)
        .await
        .expect("contact")
        .0
        .version;
    world
        .admin
        .update_object(
            CONTACT,
            serde_json::from_value(json!({
                "expected_version": version,
                "name_from": {"fields": ["custom:first", "custom:last"]},
            }))
            .expect("change"),
            context(),
        )
        .await
        .expect("name from");
    let contact = world
        .create(
            &world.member,
            CONTACT,
            json!({"custom:first": "Ana", "custom:last": "Costa"}),
        )
        .await;
    world.sync().await;
    // The office changes the surname and takes the record.
    let changed = world
        .edit(
            &world.admin,
            CONTACT,
            &contact.public_id,
            json!({"custom:last": "Officeonly"}),
        )
        .await;
    assert_eq!(changed.name, "Ana Officeonly");
    reassign(&world, CONTACT, &contact.public_id).await;
    // Offline, the member changes only the first name.
    world
        .edit(
            world.device(),
            CONTACT,
            &contact.public_id,
            json!({"custom:first": "Beatriz"}),
        )
        .await;
    world.client.reconnected();
    assert_eq!(world.sync().await.revoked, 1);
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    let kept = &drafts[0].document["kept"]["values"];
    assert_eq!(kept["custom:first"]["value"], "Beatriz");
    assert!(kept.get("name").is_none(), "the engine composed it: {kept}");
    let text = drafts[0].document.to_string();
    for server_value in ["Costa", "Officeonly", "Ana"] {
        assert!(!text.contains(server_value), "{server_value} in {text}");
    }
}

/// A field the member can no longer read is left out of a kept draft.
#[tokio::test]
async fn a_field_hidden_from_the_member_is_left_out_of_a_kept_draft() {
    let world = World::new().await;
    let bonus = world
        .admin
        .create_field(ACCOUNT, field("bonus", FieldType::Text), context())
        .await
        .expect("bonus");
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    world
        .edit(
            world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:bonus": "Paid in cash", "custom:notes": "Back door"}),
        )
        .await;
    // Reading the field now takes a permission the member does not hold.
    world
        .admin
        .update_field(
            ACCOUNT,
            "custom:bonus",
            serde_json::from_value(json!({
                "expected_version": bonus.version,
                "read_permission": "hr.bonus.read",
            }))
            .expect("change"),
            context(),
        )
        .await
        .expect("hide");
    reassign(&world, ACCOUNT, &account.public_id).await;
    world.client.reconnected();
    assert_eq!(world.sync().await.revoked, 1);
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    let kept = &drafts[0].document["kept"]["values"];
    assert_eq!(kept["custom:notes"]["value"], "Back door");
    assert!(kept.get("custom:bonus").is_none(), "{kept}");
    assert!(!drafts[0].document.to_string().contains("Paid in cash"));
}

/// Fields are kept as the push sends them: one the member may no longer
/// change, by the device's definitions, is left out.
#[tokio::test]
async fn a_field_the_member_may_no_longer_change_is_left_out_of_a_kept_draft() {
    let world = World::new().await;
    world
        .admin
        .create_field(ACCOUNT, field("rate", FieldType::Text), context())
        .await
        .expect("rate");
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    world
        .edit(
            world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:rate": "Rate typed", "custom:notes": "Back door"}),
        )
        .await;
    // Set on the device's copy of the definitions directly: the sync does
    // not carry a field's write permission to members yet (a follow-up).
    let pool = world
        .databases
        .pool(world.device().caller().tenant_id())
        .await
        .expect("pool");
    sqlx::query(
        "UPDATE field_definitions SET write_permission = 'pricing.rate.write' \
         WHERE api_name = 'custom:rate'",
    )
    .execute(&pool)
    .await
    .expect("lock");
    reassign(&world, ACCOUNT, &account.public_id).await;
    world.client.reconnected();
    assert_eq!(world.sync().await.revoked, 1);
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    let kept = &drafts[0].document["kept"]["values"];
    assert_eq!(kept["custom:notes"]["value"], "Back door");
    assert!(kept.get("custom:rate").is_none(), "{kept}");
}

#[tokio::test]
async fn form_drafts_of_a_record_that_leaves_keep_only_what_the_member_typed() {
    let world = World::new().await;
    let account = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Visit at Rua Augusta 12", "custom:tier": "gold"}),
        )
        .await;
    world.sync().await;
    let key = json!(["edit", ACCOUNT, account.public_id]).to_string();
    let document = json!({
        "format": 1,
        "key": {"kind": "edit", "object": ACCOUNT, "record": account.public_id},
        "object": ACCOUNT,
        "objectLabel": "Account",
        "record": {"id": account.public_id, "version": account.version, "name": "Visit at Rua Augusta 12"},
        "fields": {"custom:tier": {"start": "gold", "value": "silver typed", "type": "text"}},
        "startedAt": 1, "changedAt": 1,
    });
    let id = Uuid::now_v7();
    world
        .device()
        .put_local_draft(id, form_draft(&key, "edit", ACCOUNT, document))
        .await
        .expect("draft");
    reassign(&world, ACCOUNT, &account.public_id).await;
    world.client.reconnected();
    assert_eq!(world.sync().await.revoked, 1);
    let drafts = world.device().local_drafts().await.expect("drafts");
    let draft = drafts
        .iter()
        .find(|draft| draft.id == id)
        .expect("the form draft stays");
    let text = draft.document.to_string();
    assert!(text.contains("silver typed"), "{text}");
    for server_value in ["Rua Augusta", "gold"] {
        assert!(!text.contains(server_value), "{server_value} in {text}");
    }
}

#[tokio::test]
async fn form_drafts_are_limited_kept_ones_are_not_and_are_read_only() {
    let world = World::new().await;
    reassigned_with_unsent_notes(&world).await;
    let kept = world.device().local_drafts().await.expect("drafts")[0].clone();
    let document = |n: usize| json!({"format": 1, "n": n});
    for n in 0..50 {
        world
            .device()
            .put_local_draft(
                Uuid::now_v7(),
                form_draft(
                    &format!("[\"create\",\"{ACCOUNT}\",{n}]"),
                    "create",
                    ACCOUNT,
                    document(n),
                ),
            )
            .await
            .expect("within the limit, the kept draft not counted");
    }
    let past = world
        .device()
        .put_local_draft(
            Uuid::now_v7(),
            form_draft("[\"create\",\"x\",51]", "create", ACCOUNT, document(51)),
        )
        .await;
    assert!(
        matches!(&past, Err(ObjectError::Validation(issues)) if issues[0].code == "drafts.limit"),
        "{past:?}"
    );
    let mut over = form_draft(&kept.key, "edit", ACCOUNT, document(0));
    over.expected_revision = kept.revision;
    assert!(matches!(
        world.device().put_local_draft(kept.id, over).await,
        Err(ObjectError::Conflict("drafts.kept_read_only"))
    ));
}

#[tokio::test]
async fn a_draft_keeps_its_form_and_a_repeated_write_changes_nothing() {
    let world = World::new().await;
    let id = Uuid::now_v7();
    let key = json!(["create", ACCOUNT, 1]).to_string();
    let first = world
        .device()
        .put_local_draft(
            id,
            form_draft(&key, "create", ACCOUNT, json!({"format": 1, "v": 1})),
        )
        .await
        .expect("draft");
    assert_eq!(first.revision, 1);
    // A retry of the same write, after a lost answer, is the same draft.
    let again = world
        .device()
        .put_local_draft(
            id,
            form_draft(&key, "create", ACCOUNT, json!({"format": 1, "v": 1})),
        )
        .await
        .expect("again");
    assert_eq!(again, first);
    for (key, kind, object) in [
        (json!(["create", CONTACT, 1]).to_string(), "create", CONTACT),
        (key.clone(), "edit", ACCOUNT),
        (key.clone(), "create", CONTACT),
    ] {
        let mut moved = form_draft(&key, kind, object, json!({"format": 1, "v": 2}));
        moved.expected_revision = 1;
        assert!(matches!(
            world.device().put_local_draft(id, moved).await,
            Err(ObjectError::Conflict("drafts.key_changed"))
        ));
    }
}

#[tokio::test]
async fn a_clock_run_ahead_on_a_lease_it_locks_expires_nothing() {
    let world = World::new().await;
    world.sync().await;
    world
        .device()
        .set_offline_limit(3_600)
        .await
        .expect("limit");
    world
        .device()
        .put_local_draft(
            Uuid::now_v7(),
            form_draft(
                "[\"create\",\"o\",1]",
                "create",
                ACCOUNT,
                json!({"format": 1}),
            ),
        )
        .await
        .expect("draft");
    let ahead = chrono::Utc::now() + chrono::Duration::days(400);
    assert_eq!(
        world
            .device()
            .sweep_local_drafts_at(ahead)
            .await
            .expect("sweep"),
        0
    );
    assert_eq!(
        world.device().local_drafts().await.expect("drafts").len(),
        1
    );
}

#[tokio::test]
async fn a_draft_written_while_the_clock_ran_ahead_still_expires() {
    let world = World::new().await;
    world
        .device()
        .put_local_draft(
            Uuid::now_v7(),
            form_draft(
                "[\"create\",\"o\",1]",
                "create",
                ACCOUNT,
                json!({"format": 1}),
            ),
        )
        .await
        .expect("draft");
    // The clock is put back a month: the draft reads as written in the
    // future, and is moved back to now.
    let corrected = chrono::Utc::now() - chrono::Duration::days(30);
    assert_eq!(
        world
            .device()
            .sweep_local_drafts_at(corrected)
            .await
            .expect("sweep"),
        0
    );
    // A week and a day after that, it has expired.
    assert_eq!(
        world
            .device()
            .sweep_local_drafts_at(corrected + chrono::Duration::days(8))
            .await
            .expect("sweep"),
        1
    );
}

#[tokio::test]
async fn drafts_never_fail_a_sync() {
    let world = World::new().await;
    world.sync().await;
    // The server cannot answer the draft expiry.
    world
        .client
        .transport()
        .drafts_fail
        .store(true, Ordering::Relaxed);
    world.client.reconnected();
    world
        .client
        .sync_once(context())
        .await
        .expect("a sync without the expiry");
    // The sweep fails: its table is gone from the file.
    let tenant = world.device().caller().tenant_id();
    let pool = world.databases.pool(tenant).await.expect("pool");
    sqlx::query("DROP TABLE replica_drafts")
        .execute(&pool)
        .await
        .expect("drop");
    world.client.reconnected();
    let report = world
        .client
        .sync_once(context())
        .await
        .expect("a sync without the sweep");
    assert_eq!(report.drafts_expired, 0);
}

// --- My day on the phone (ADR 0041 §8) ---------------------------------------

const FS: &str = "platform.fieldservice";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const CHECKLIST_ITEM: &str = "platform.fieldservice:checklist_item";

fn fs(name: &str) -> String {
    format!("{FS}:{name}")
}

fn days_from_now(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).to_rfc3339()
}

/// Installs Field Service on the server and lets the member's role read
/// jobs and work their own visits and checklist items, as the Technician
/// template does (ADR 0041 §7).
async fn install_field_service(world: &World) {
    let manifest = plugin_contract::Manifest::parse_toml(include_str!(
        "../../../plugins/field-service/plugin.toml"
    ))
    .expect("manifest");
    let installer = ObjectService::new(
        world.store.clone(),
        ObjectCaller::plugin_installer(world.tenant, world.admin.caller().user_id(), FS),
    );
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(FS, context())
        .await
        .expect("resume");
    let own = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for (object, access) in [
        (
            JOB,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
        ),
        (VISIT, own),
        (CHECKLIST_ITEM, own),
    ] {
        world
            .admin
            .set_object_permission(object, world.role, access, context())
            .await
            .expect("technician access");
    }
}

/// A job the office made, and a visit to it `days` from now that the member
/// owns, with one checklist item.
async fn visit_in(world: &World, days: i64, name: &str) -> (Record, Record, Record) {
    let job = world
        .create(
            &world.admin,
            JOB,
            json!({"name": format!("Job for {name}")}),
        )
        .await;
    let visit = world
        .create(
            &world.member,
            VISIT,
            json!({
                "name": name,
                fs("job"): job.public_id,
                fs("scheduled_start"): days_from_now(days),
            }),
        )
        .await;
    let item = world
        .create(
            &world.member,
            CHECKLIST_ITEM,
            json!({"name": "Check the pressure", fs("visit"): visit.public_id}),
        )
        .await;
    (job, visit, item)
}

#[tokio::test]
async fn pinned_visits_with_their_jobs_and_checklists_are_kept_on_the_device() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (job, today, item) = visit_in(&world, 0, "Today").await;
    let (later_job, later, later_item) = visit_in(&world, 20, "In three weeks").await;
    world.sync().await;
    for (object, id) in [
        (VISIT, &today.public_id),
        (JOB, &job.public_id),
        (CHECKLIST_ITEM, &item.public_id),
        (VISIT, &later.public_id),
    ] {
        assert!(world.on_device(object, id).await.is_some(), "{id} synced");
    }
    let definitions = world
        .device()
        .describe(VISIT)
        .await
        .expect("visit on the device")
        .0;
    assert!(
        definitions.device_pin.is_some(),
        "the pin travels with the definitions"
    );

    // The replica loses records the change log will not bring again, as a
    // device whose storage dropped them would.
    for (object, ids) in [
        (
            VISIT,
            vec![today.public_id.clone(), later.public_id.clone()],
        ),
        (
            JOB,
            vec![job.public_id.clone(), later_job.public_id.clone()],
        ),
        (
            CHECKLIST_ITEM,
            vec![item.public_id.clone(), later_item.public_id.clone()],
        ),
    ] {
        world
            .device()
            .forget_remote(object, &ids)
            .await
            .expect("forgotten");
    }
    let report = world.sync().await;
    assert_eq!(report.pinned, 3, "{report:?}");
    let kept = world
        .on_device(VISIT, &today.public_id)
        .await
        .expect("the pinned visit is back");
    assert_eq!(
        kept.version, today.version,
        "in full, at the server's version"
    );
    assert!(kept.values.contains_key(&fs("scheduled_start")));
    assert!(world.on_device(JOB, &job.public_id).await.is_some());
    assert!(world
        .on_device(CHECKLIST_ITEM, &item.public_id)
        .await
        .is_some());
    // Outside the pin, nothing is fetched back.
    assert!(world.on_device(VISIT, &later.public_id).await.is_none());
    assert!(world.on_device(JOB, &later_job.public_id).await.is_none());
    assert!(world
        .on_device(CHECKLIST_ITEM, &later_item.public_id)
        .await
        .is_none());
    // Nothing missing: the next sync fetches nothing.
    assert_eq!(world.sync().await.pinned, 0);
}

#[tokio::test]
async fn a_pinned_visit_the_member_loses_still_leaves_the_device() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, today, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;
    assert!(world.on_device(VISIT, &today.public_id).await.is_some());

    // The office reassigns it: visits are private to their owner.
    let office = world.admin.caller().user_id();
    world
        .admin
        .change_owner(VISIT, &today.public_id, office, today.version, context())
        .await
        .expect("reassigned");
    world.client.reconnected();
    let report = world.sync().await;
    assert!(report.revoked >= 1, "{report:?}");
    assert_eq!(report.pinned, 0, "the pin never brings it back");
    assert!(world.on_device(VISIT, &today.public_id).await.is_none());
}

/// What the server's audit log says about the device's clock on each
/// change to `record`, oldest first.
async fn device_clock_entries(world: &World, record: &str) -> Vec<Value> {
    let pool = world.databases.pool(world.tenant).await.expect("pool");
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT metadata FROM audit_log WHERE target LIKE ?1 ORDER BY occurred_at",
    )
    .bind(format!("%{record}%"))
    .fetch_all(&pool)
    .await
    .expect("audit");
    rows.iter()
        .filter_map(|metadata| {
            let metadata: Value = serde_json::from_str(metadata).expect("json");
            metadata.get("device_clock").cloned()
        })
        .collect()
}

#[tokio::test]
async fn offline_status_changes_ticks_and_notes_push_in_order_with_the_devices_times() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, item) = visit_in(&world, 0, "Today").await;
    let report = world.sync().await;
    let definitions = report.definitions.expect("definitions");
    assert!(
        definitions
            .automations
            .contains(&format!("{VISIT}.started_at_on_start")),
        "the device runs the visit's before-save automations: {definitions:?}"
    );

    // Offline: On my way, Start, a tick, a note, then Done, each an
    // ordinary record change on the device.
    world.client.transport().down.store(true, Ordering::Relaxed);
    let status = fs("status");
    world
        .edit(
            world.device(),
            VISIT,
            &visit.public_id,
            json!({status.clone(): "on_the_way"}),
        )
        .await;
    let started = world
        .edit(
            world.device(),
            VISIT,
            &visit.public_id,
            json!({status.clone(): "in_progress"}),
        )
        .await;
    let started_at = started
        .values
        .get(&fs("started_at"))
        .cloned()
        .expect("Start sets the start on the device, with its clock");
    world
        .edit(
            world.device(),
            CHECKLIST_ITEM,
            &item.public_id,
            json!({fs("done"): true}),
        )
        .await;
    world
        .edit(
            world.device(),
            CHECKLIST_ITEM,
            &item.public_id,
            json!({fs("note"): "Pressure was low"}),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    let done = world
        .edit(
            world.device(),
            VISIT,
            &visit.public_id,
            json!({status.clone(): "done", fs("completion_notes"): "Serviced"}),
        )
        .await;
    let finished_at = done
        .values
        .get(&fs("finished_at"))
        .cloned()
        .expect("Done sets the end on the device");
    assert_ne!(started_at, finished_at);
    // Queued in the order the member made them: the visit first.
    let queue = world.device().push_queue().await.expect("queue");
    let order: Vec<&str> = queue
        .operations
        .iter()
        .map(|operation| operation.public_id.as_str())
        .collect();
    assert_eq!(
        order,
        vec![visit.public_id.as_str(), item.public_id.as_str()]
    );

    // Back online, later: the times stay the device's.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world.client.reconnected();
    let report = world.sync().await;
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.values.get(&status), Some(&json!("done")));
    assert_eq!(server.values.get(&fs("started_at")), Some(&started_at));
    assert_eq!(server.values.get(&fs("finished_at")), Some(&finished_at));
    assert_eq!(
        server.values.get(&fs("completion_notes")),
        Some(&json!("Serviced"))
    );
    let server_item = world.on_server(CHECKLIST_ITEM, &item.public_id).await;
    assert_eq!(server_item.values.get(&fs("done")), Some(&json!(true)));
    assert_eq!(
        server_item.values.get(&fs("note")),
        Some(&json!("Pressure was low"))
    );

    // Marked as asserted by the device, beside the server's own clock.
    let marks = device_clock_entries(&world, &visit.public_id).await;
    assert_eq!(marks.len(), 1, "{marks:?}");
    let mark = &marks[0];
    assert_eq!(mark["asserted_by"], json!("device"));
    let mut fields: Vec<&str> = mark["fields"]
        .as_array()
        .expect("fields")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    fields.sort_unstable();
    assert_eq!(fields, vec![fs("finished_at"), fs("started_at")]);
    assert!(mark["device_sent_at"].is_string() && mark["received_at"].is_string());
    // The checklist item's tick sets no time.
    assert!(device_clock_entries(&world, &item.public_id)
        .await
        .is_empty());
}

#[tokio::test]
async fn only_a_devices_push_may_say_a_time_came_from_its_clock() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    let request: CompositeRequest = serde_json::from_value(json!({
        "operations": [{
            "method": "update",
            "reference": "r0",
            "object": VISIT,
            "id": visit.public_id,
            "expected_version": visit.version,
            "values": {fs("started_at"): "2020-01-01T00:00:00Z"},
            "device_clock": {"fields": [fs("started_at")], "sent_at": "2020-01-01T00:00:00Z"},
        }]
    }))
    .expect("request");
    let outcomes = world
        .member
        .composite(&request, context().with_source(MutationSource::web()))
        .await
        .expect("composite");
    let CompositeOutcome::Failed(error) = &outcomes[0].1 else {
        panic!("refused: {outcomes:?}");
    };
    assert!(
        matches!(error, ObjectError::Validation(issues)
            if issues[0].code == device_clock::DEVICE_CLOCK_NOT_ACCEPTED),
        "{error:?}"
    );
}

/// ADR 0041 §8: the office cancels a visit while the member, offline,
/// starts it. The push meets a conflict that shows, field by field, the
/// office's value and the member's against what both started from; the
/// member's other changes merge on their own.
#[tokio::test]
async fn a_visit_the_office_cancelled_offline_waits_for_the_member_field_by_field() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    world.client.transport().down.store(true, Ordering::Relaxed);
    world
        .edit(
            world.device(),
            VISIT,
            &visit.public_id,
            json!({fs("status"): "in_progress", fs("completion_notes"): "Gate code 4411"}),
        )
        .await;
    world
        .edit(
            &world.admin,
            VISIT,
            &visit.public_id,
            json!({fs("status"): "cancelled"}),
        )
        .await;

    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    let report = world.sync().await;
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    let pending = &report.conflicts[0];
    assert_eq!(pending.public_id, visit.public_id);
    let status = pending
        .merge
        .conflicts
        .iter()
        .find(|conflict| conflict.field == fs("status"))
        .expect("the status needs the member's choice");
    assert_eq!(status.local, json!("in_progress"));
    assert_eq!(status.server, json!("cancelled"));
    // The member's note is kept on the device until they choose.
    let held = world
        .on_device(VISIT, &visit.public_id)
        .await
        .expect("held");
    assert_eq!(
        held.values.get(&fs("completion_notes")),
        Some(&json!("Gate code 4411"))
    );
    assert_eq!(
        world
            .on_server(VISIT, &visit.public_id)
            .await
            .values
            .get(&fs("status")),
        Some(&json!("cancelled"))
    );
}
