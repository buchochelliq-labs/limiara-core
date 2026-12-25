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
        "read_permission": field.read_permission,
        "write_permission": field.write_permission,
        "read_only": field.read_only,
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
        ObjectError::Refused(code, _) => (403, *code),
        _ => (500, "platform.unexpected"),
    };
    (status, json!({"status": status, "code": code}))
}

/// The workspace API for one member, in process.
struct LocalTransport {
    /// The member as the server sees them now; swapped when a test changes
    /// their permissions, as a change to their roles does.
    server: Arc<std::sync::Mutex<ObjectService>>,
    /// The server's store, for the engine a stream builds at each poll.
    store: Arc<dyn ObjectStore>,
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
    /// `GET /sync/pins` fails, like a server error on that route alone.
    no_pins: AtomicBool,
    /// Every composite operation sent, as JSON, in order.
    sent: std::sync::Mutex<Vec<Value>>,
    /// The next composite request reaches the server, but its answer is
    /// lost on the way back.
    lose_answer: AtomicBool,
    /// Saves to Contacts answer `500`, like a server failing only there.
    exports_fail: AtomicBool,
    /// The server sends no access version, like one older than it.
    no_access_version: AtomicBool,
    /// How many times the object list was read: once each time the
    /// definitions are taken.
    definitions_read: std::sync::atomic::AtomicUsize,
    /// `POST /sync/revocations` answers `500`.
    revocations_fail: AtomicBool,
}

impl LocalTransport {
    fn server(&self) -> ObjectService {
        self.server.lock().expect("server").clone()
    }

    /// The member's access version as the change feed sends it: the
    /// server's digest of the caller it built for the request.
    fn access_version(&self, server: &ObjectService) -> Option<String> {
        (!self.no_access_version.load(Ordering::Relaxed)).then(|| server.caller().access_version())
    }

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
        self.definitions_read.fetch_add(1, Ordering::Relaxed);
        let objects = self.server().list_objects().await.map_err(server_error)?;
        Ok(objects
            .iter()
            .filter(|(_, access)| access.read)
            .map(|(object, access)| object_json(object, *access, false))
            .collect())
    }

    async fn describe(&self, api_name: &str) -> Result<Option<Value>, SyncError> {
        self.check()?;
        match self.server().describe(api_name).await {
            Ok((object, access)) => Ok(Some(object_json(&object, access, true))),
            Err(ObjectError::NotFound) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }

    async fn validation_rules(&self, api_name: &str) -> Result<Option<Vec<Value>>, SyncError> {
        self.check()?;
        match self.server().validation_rules(api_name).await {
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
        match self.server().assistant_policy().await {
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
            .server()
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
        let settings = self.server().draft_settings().await.map_err(server_error)?;
        Ok(Some(settings.expiry_days))
    }

    async fn quick_actions(&self, api_name: &str) -> Result<Option<Vec<Value>>, SyncError> {
        self.check()?;
        match self.server().quick_actions(api_name).await {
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
        self.sent.lock().expect("sent").extend(
            serde_json::to_value(&request.operations)
                .expect("operations")
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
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
            .server()
            .composite(
                &request,
                context().with_source(MutationSource::device(Some(DEVICE_ID))),
            )
            .await
            .map_err(server_error)?;
        if self.lose_answer.swap(false, Ordering::Relaxed) {
            return Err(SyncError::Transport("connection reset".into()));
        }
        let during = self.define_during_push.lock().expect("hook").take();
        if let Some((admin, id)) = during {
            admin
                .create_field(ACCOUNT, field("late", FieldType::Text), context())
                .await
                .expect("late field");
            let current = self
                .server()
                .get_record(ACCOUNT, &id, false)
                .await
                .expect("record");
            self.server()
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
        match self.server().get_record(api_name, public_id, true).await {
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
        let server = self.server();
        let page = server
            .list_changes(after, Some(limit), None)
            .await
            .map_err(server_error)?;
        Ok(ChangesPage {
            access_version: self.access_version(&server),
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
    /// event whenever the version or the member's access version moves,
    /// then each visible change, polling until the stream's lifetime ends.
    /// Like the server's, it resolves the member's roles at every poll but
    /// keeps the permissions the request began with.
    async fn stream(&self, after: Option<i64>) -> Result<EventStream, SyncError> {
        use futures_util::StreamExt;
        self.check()?;
        if after.is_some() && self.expire.swap(false, Ordering::Relaxed) {
            return Err(SyncError::PositionExpired);
        }
        self.server()
            .list_changes(after, Some(1), None)
            .await
            .map_err(server_error)?;
        self.streams.fetch_add(1, Ordering::Relaxed);
        let lifetime = *self.stream_lifetime.lock().expect("lifetime");
        // Like the server, a task of its own produces the events, so a
        // client that stops reading for a while holds no server transaction.
        let (events, received) = tokio::sync::mpsc::channel(64);
        let began = self.server();
        let live = self.server.clone();
        let store = self.store.clone();
        let says_access = !self.no_access_version.load(Ordering::Relaxed);
        tokio::spawn(async move {
            let deadline = tokio::time::Instant::now() + lifetime;
            let mut after = after;
            let mut metadata = None;
            let mut access = None;
            while tokio::time::Instant::now() < deadline {
                // The host builds the engine again at every poll: the
                // request's permissions, and the member's roles as they
                // are now.
                let roles = live.lock().expect("server").caller().role_ids().to_vec();
                let server = ObjectService::new(
                    store.clone(),
                    ObjectCaller::new(
                        began.caller().tenant_id(),
                        began.caller().user_id(),
                        began.caller().permissions().clone(),
                        roles,
                    ),
                );
                let Ok(page) = server.list_changes(after, Some(200), None).await else {
                    return;
                };
                let mut batch = Vec::new();
                let now = says_access.then(|| server.caller().access_version());
                if metadata != Some(page.metadata_version) || access != now {
                    metadata = Some(page.metadata_version);
                    access.clone_from(&now);
                    batch.push(StreamEvent::Metadata {
                        version: page.metadata_version,
                        access_version: now,
                    });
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
            .server()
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
        self.server()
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
        if self.revocations_fail.load(Ordering::Relaxed) {
            return Err(SyncError::Server {
                status: 500,
                code: "internal_error".into(),
            });
        }
        assert!(records.values().map(Vec::len).sum::<usize>() <= 1_000);
        self.server()
            .revocations(records)
            .await
            .map_err(server_error)
    }

    async fn before_save_automations(
        &self,
        api_name: &str,
    ) -> Result<Option<Vec<Value>>, SyncError> {
        self.check()?;
        match self.server().replica_automations(api_name).await {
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
        if self.no_pins.load(Ordering::Relaxed) {
            return Err(server_error(ObjectError::Invariant));
        }
        self.server()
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
    /// The device replica's own workspace file.
    device_tenant: Uuid,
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
        Self::build_as(&[], configure).await
    }

    /// A world whose member holds `permissions`, on the server and on the
    /// device.
    async fn build_as(
        permissions: &[&str],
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
        let member = ObjectService::new(
            store.clone(),
            caller(tenant, member_id, permissions, &[role]),
        );
        let device_tenant = Uuid::now_v7();
        let device = ObjectService::new(
            store.clone(),
            caller(device_tenant, member_id, permissions, &[Uuid::now_v7()]),
        )
        .with_replica()
        .with_client_ids();
        let client = configure(SyncClient::new(
            device,
            LocalTransport {
                server: Arc::new(std::sync::Mutex::new(member.clone())),
                store: store.clone(),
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
                no_pins: AtomicBool::new(false),
                sent: std::sync::Mutex::new(Vec::new()),
                lose_answer: AtomicBool::new(false),
                exports_fail: AtomicBool::new(false),
                no_access_version: AtomicBool::new(false),
                definitions_read: std::sync::atomic::AtomicUsize::new(0),
                revocations_fail: AtomicBool::new(false),
            },
        ));
        Self {
            _directory: directory,
            databases: databases.clone(),
            store,
            tenant,
            device_tenant,
            admin,
            member_id,
            role,
            member,
            client,
        }
    }

    fn device(&self) -> Arc<ObjectService> {
        self.client.engine()
    }

    /// The member's permissions change on the server, as when a role of
    /// theirs gains or loses one: no definition and no record moves.
    fn member_holds(&self, permissions: &[&str]) {
        *self.client.transport().server.lock().expect("server") = ObjectService::new(
            self.store.clone(),
            caller(self.tenant, self.member_id, permissions, &[self.role]),
        );
    }

    /// The member's permissions and roles change on the server.
    fn member_is(&self, permissions: &[&str], roles: &[Uuid]) {
        *self.client.transport().server.lock().expect("server") = ObjectService::new(
            self.store.clone(),
            caller(self.tenant, self.member_id, permissions, roles),
        );
    }

    /// The device's engine for a member holding `permissions`, as the app
    /// makes one when it rereads the member's profile.
    fn device_as(&self, permissions: &[&str]) -> ObjectService {
        self.device_as_roles(permissions, self.device().caller().role_ids())
    }

    fn device_as_roles(&self, permissions: &[&str], roles: &[Uuid]) -> ObjectService {
        ObjectService::new(
            self.store.clone(),
            caller(self.device_tenant, self.member_id, permissions, roles),
        )
        .with_replica()
        .with_client_ids()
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
            &world.device(),
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "gold"}),
        )
        .await;
    let ada = world
        .create(
            &world.device(),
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
            &world.device(),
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
            &world.device(),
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
            &world.device(),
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
            &world.device(),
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
            &world.device(),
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
                    &world.device(),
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
                &world.device(),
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
            "address_lookup": {"ios": false, "web": true, "saved_ios": true},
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
    assert_eq!(read.address_lookup.saved_ios, Some(true));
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
        .create(&world.device(), ACCOUNT, json!({"name": "Made offline"}))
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
            &world.device(),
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
            &world.device(),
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
            &world.device(),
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
            ..LocalDraftNotices::default()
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
            &world.device(),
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
            &world.device(),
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
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:rate": "Rate typed", "custom:notes": "Back door"}),
        )
        .await;
    // Set on the device's copy of the definitions directly, so the push
    // queue still holds the edit when the record leaves.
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
    // Pins are asked for after a reconnect, new definitions, or now and
    // then; not on every sync.
    world.client.reconnected();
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
    world.client.reconnected();
    assert_eq!(world.sync().await.pinned, 0);
}

/// The server is asked about 1,000 records at a time, so an account and
/// its contacts can be in different requests.
#[tokio::test]
async fn an_overtaken_restore_is_told_once_across_revocation_requests() {
    let world = World::new().await;
    let mut account = field("account", FieldType::MasterDetail);
    account.reference_object = Some(ACCOUNT.into());
    world
        .admin
        .create_field(CONTACT, account, context())
        .await
        .expect("master-detail");
    let member = &world.member;
    let acme = world.create(member, ACCOUNT, json!({"name": "Acme"})).await;
    for name in ["One", "Two"] {
        let values = json!({"name": name, "custom:account": acme.public_id});
        world.create(member, CONTACT, values).await;
    }
    world.sync().await;
    let device = world.device();
    device
        .delete_record(ACCOUNT, &acme.public_id, acme.version, context())
        .await
        .expect("deleted here");
    world.sync().await;

    // Offline, the member restores the account, and its contacts with it.
    let held = device
        .get_record(ACCOUNT, &acme.public_id, true)
        .await
        .expect("in the bin here");
    device
        .undelete_record(ACCOUNT, &acme.public_id, held.version, context())
        .await
        .expect("restored here");
    let queued = device.push_queue().await.expect("queue").operations;
    assert_eq!(queued.len(), 3, "{queued:?}");

    // Accounts the server does not know fill the first request, so the
    // contacts, which come after them, open the second.
    let manifest = device.replica_manifest().await.expect("manifest");
    let ahead: usize = manifest
        .iter()
        .filter(|(object, _)| object.as_str() < CONTACT)
        .map(|(_, ids)| ids.len())
        .sum();
    for number in ahead..1_000 {
        let filler = platform_objects::RemoteRecord {
            public_id: format!("filler-{number}"),
            name: "Filler".into(),
            notes: None,
            owner_id: acme.owner_id,
            values: acme.values.clone().into_iter().collect(),
            version: 1,
            created_at: acme.created_at,
            created_by: None,
            updated_at: acme.updated_at,
            updated_by: None,
            touched_at: acme.touched_at,
            archived_at: None,
            deleted_at: None,
            deleted_by: None,
        };
        device
            .apply_remote(ACCOUNT, &filler, None)
            .await
            .expect("held here");
    }

    // Meanwhile an administrator deletes the account for good.
    let admin = ObjectService::new(
        world.store.clone(),
        world.admin.caller().clone().in_person(),
    );
    let chosen = platform_objects::BinDeletion {
        record: platform_objects::BinChoice {
            object: ACCOUNT.into(),
            public_id: acme.public_id.clone(),
            version: world.on_server(ACCOUNT, &acme.public_id).await.version,
        },
        linked: 2,
    };
    let done = admin
        .delete_from_bin(&[chosen], context())
        .await
        .expect("deleted for good");
    assert_eq!(done.deleted, 3, "{done:?}");

    world.client.reconnected();
    world.sync().await;
    world.client.reconnected();
    world.sync().await;
    let left = device.replica_manifest().await.expect("manifest");
    assert_eq!((left.get(ACCOUNT), left.get(CONTACT)), (None, None));
    let notices = device.local_draft_notices().await.expect("notices");
    assert_eq!(notices.unrestored, 1);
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
            &world.device(),
            VISIT,
            &visit.public_id,
            json!({status.clone(): "on_the_way"}),
        )
        .await;
    let set_off_at = world
        .on_device(VISIT, &visit.public_id)
        .await
        .and_then(|visit| visit.values.get(&fs("set_off_at")).cloned())
        .expect("On my way sets when the member set off, with its clock");
    let started = world
        .edit(
            &world.device(),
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
            &world.device(),
            CHECKLIST_ITEM,
            &item.public_id,
            json!({fs("done"): true}),
        )
        .await;
    world
        .edit(
            &world.device(),
            CHECKLIST_ITEM,
            &item.public_id,
            json!({fs("note"): "Pressure was low"}),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    let done = world
        .edit(
            &world.device(),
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
    assert_eq!(server.values.get(&fs("set_off_at")), Some(&set_off_at));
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

    // Marked as asserted by the device, beside the server's own clock: each
    // status change went as its own update, each with the time it set.
    let marks = device_clock_entries(&world, &visit.public_id).await;
    assert_eq!(marks.len(), 3, "{marks:?}");
    for (mark, field) in marks
        .iter()
        .zip([fs("set_off_at"), fs("started_at"), fs("finished_at")])
    {
        assert_eq!(mark["asserted_by"], json!("device"));
        assert_eq!(mark["fields"], json!([field]));
        assert!(mark["device_sent_at"].is_string() && mark["received_at"].is_string());
        assert!(mark.get("after_received").is_none(), "{mark}");
    }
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
            &world.device(),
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

// --- Review fixes (ADR 0041 §8) ---------------------------------------------

/// An administrator's automation on `object`, from its JSON shape.
async fn automation(world: &World, object: &str, automation: Value) -> Automation {
    let input: CreateAutomation = serde_json::from_value(automation).expect("automation");
    world
        .admin
        .create_automation(object, input, context())
        .await
        .expect("created")
}

/// A before-save automation setting `field` from `formula` when
/// `condition` holds.
fn before_save(name: &str, condition: Option<&str>, field: &str, formula: &str) -> Value {
    json!({
        "name": name,
        "trigger": "create_or_update",
        "timing": "before_save",
        "condition": condition,
        "actions": [{"type": "update_record", "values": [{"field": field, "formula": formula}]}],
    })
}

async fn add_field(world: &World, object: &str, field: CreateField) {
    world
        .admin
        .create_field(object, field, context())
        .await
        .expect("field");
}

/// A device's push, as the workspace API passes it on.
async fn device_push(world: &World, operation: Value) -> CompositeOutcome {
    let request: CompositeRequest =
        serde_json::from_value(json!({"operations": [operation]})).expect("request");
    let mut outcomes = world
        .member
        .composite(
            &request,
            context().with_source(MutationSource::device(Some(DEVICE_ID))),
        )
        .await
        .expect("composite");
    outcomes.remove(0).1
}

#[tokio::test]
async fn an_automation_that_reads_what_it_sets_runs_once_on_the_server() {
    let world = World::new().await;
    add_field(&world, ACCOUNT, field("saves", FieldType::Number)).await;
    automation(
        &world,
        ACCOUNT,
        before_save(
            "count_saves",
            None,
            "custom:saves",
            "BLANKVALUE(custom:saves, 0) + 1",
        ),
    )
    .await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let saves = |record: &Record| record.values.get("custom:saves").and_then(Value::as_f64);
    assert_eq!(saves(&account), Some(1.0));
    world.sync().await;
    // The device does not take it: it would add one there, then the
    // server would add one again to the value pushed.
    let listed = world
        .client
        .transport()
        .server()
        .replica_automations(ACCOUNT)
        .await
        .expect("listed");
    assert!(listed.is_empty(), "{listed:?}");

    world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:notes": "Called"}),
        )
        .await;
    world.sync().await;
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    assert_eq!(saves(&server), Some(2.0), "one save, one count");
}

#[tokio::test]
async fn a_clock_call_however_spaced_marks_the_devices_time() {
    let world = World::new().await;
    add_field(&world, ACCOUNT, field("reviewed_at", FieldType::DateTime)).await;
    automation(
        &world,
        ACCOUNT,
        before_save(
            "reviewed_once",
            Some("custom:tier = 'gold' && ISBLANK(custom:reviewed_at)"),
            "custom:reviewed_at",
            "NOW\n  ()",
        ),
    )
    .await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    world.client.transport().down.store(true, Ordering::Relaxed);
    let edited = world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    let reviewed = edited
        .values
        .get("custom:reviewed_at")
        .cloned()
        .expect("set on the device");
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world.sync().await;
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    assert_eq!(server.values.get("custom:reviewed_at"), Some(&reviewed));
    let marks = device_clock_entries(&world, &account.public_id).await;
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert_eq!(marks[0]["fields"], json!(["custom:reviewed_at"]));
}

#[tokio::test]
async fn a_time_the_server_set_itself_is_never_labelled_the_devices() {
    let world = World::new().await;
    add_field(&world, ACCOUNT, field("touched", FieldType::DateTime)).await;
    // Unguarded: the server sets it again on push, with its own clock.
    automation(
        &world,
        ACCOUNT,
        before_save(
            "touch",
            Some("ISCHANGED(custom:tier)"),
            "custom:touched",
            "NOW()",
        ),
    )
    .await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    world.client.transport().down.store(true, Ordering::Relaxed);
    let edited = world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "silver"}),
        )
        .await;
    let on_device = edited.values.get("custom:touched").cloned().expect("set");
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world.sync().await;
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    assert_ne!(server.values.get("custom:touched"), Some(&on_device));
    assert!(
        device_clock_entries(&world, &account.public_id)
            .await
            .is_empty(),
        "the server's own time"
    );
}

#[tokio::test]
async fn a_marker_stamps_only_values_the_device_sent_and_the_server_kept() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    // Naming Finished at without sending it stamps nothing.
    let outcome = device_push(
        &world,
        json!({
            "method": "update",
            "reference": "r0",
            "object": VISIT,
            "id": visit.public_id,
            "expected_version": visit.version,
            "values": {fs("completion_notes"): "Gate code 4411"},
            "device_clock": {"fields": [fs("finished_at")], "sent_at": "2026-12-22T10:00:00Z"},
        }),
    )
    .await;
    assert!(
        matches!(outcome, CompositeOutcome::Done { .. }),
        "{outcome:?}"
    );
    assert!(device_clock_entries(&world, &visit.public_id)
        .await
        .is_empty());

    // Naming a field that is not a date and time is refused, with the
    // malformed marker's own code.
    let current = world.on_server(VISIT, &visit.public_id).await;
    let outcome = device_push(
        &world,
        json!({
            "method": "update",
            "reference": "r0",
            "object": VISIT,
            "id": visit.public_id,
            "expected_version": current.version,
            "values": {fs("status"): "on_the_way"},
            "device_clock": {"fields": [fs("status")], "sent_at": "2026-12-22T10:00:00Z"},
        }),
    )
    .await;
    let CompositeOutcome::Failed(ObjectError::Validation(issues)) = &outcome else {
        panic!("refused: {outcome:?}");
    };
    assert_eq!(issues[0].code, device_clock::DEVICE_CLOCK_INVALID);
    let outcome = device_push(
        &world,
        json!({
            "method": "update",
            "reference": "r0",
            "object": VISIT,
            "id": visit.public_id,
            "expected_version": current.version,
            "values": {fs("status"): "on_the_way"},
            "device_clock": {"fields": [], "sent_at": "2026-12-22T10:00:00Z"},
        }),
    )
    .await;
    let CompositeOutcome::Failed(ObjectError::Validation(issues)) = &outcome else {
        panic!("refused: {outcome:?}");
    };
    assert_eq!(issues[0].code, device_clock::DEVICE_CLOCK_INVALID);
    assert_eq!(
        world
            .on_server(VISIT, &visit.public_id)
            .await
            .values
            .get(&fs("status")),
        current.values.get(&fs("status")),
        "nothing changed"
    );
}

#[tokio::test]
async fn automations_reading_a_hidden_field_stay_off_the_members_device() {
    let world = World::new().await;
    let secret = "custom.accounts.margin.read";
    let author = ObjectService::new(
        world.store.clone(),
        caller(
            world.tenant,
            world.admin.caller().user_id(),
            &[
                OBJECTS_MANAGE_PERMISSION,
                RECORDS_MODIFY_ALL_PERMISSION,
                secret,
            ],
            &[],
        ),
    );
    let mut margin = field("margin", FieldType::Number);
    margin.read_permission = Some(secret.into());
    author
        .create_field(ACCOUNT, margin, context())
        .await
        .expect("margin");
    add_field(&world, ACCOUNT, field("band", FieldType::Text)).await;
    for (name, condition, target, formula) in [
        (
            "reads_hidden",
            None,
            "custom:band",
            "IF(custom:margin > 10, 'high', 'low')",
        ),
        (
            "hidden_condition",
            Some("custom:margin > 10"),
            "custom:band",
            "'high'",
        ),
        ("sets_hidden", None, "custom:margin", "1"),
        (
            "plain",
            Some("ISBLANK(custom:band)"),
            "custom:band",
            "'new'",
        ),
    ] {
        let input: CreateAutomation =
            serde_json::from_value(before_save(name, condition, target, formula))
                .expect("automation");
        author
            .create_automation(ACCOUNT, input, context())
            .await
            .expect("created");
    }
    let listed = |service: ObjectService| async move {
        let mut names: Vec<String> = service
            .replica_automations(ACCOUNT)
            .await
            .expect("listed")
            .into_iter()
            .map(|automation| automation.name)
            .collect();
        names.sort();
        names
    };
    // The member cannot read the margin: only the automation that never
    // names it reaches their device.
    assert_eq!(listed(world.member.clone()).await, vec!["plain"]);
    // One who reads it gets those that do not apply twice: the others read
    // what another of them sets, the margin or the band.
    let reader = ObjectService::new(
        world.store.clone(),
        caller(world.tenant, Uuid::now_v7(), &[secret], &[world.role]),
    );
    assert_eq!(listed(reader).await, vec!["sets_hidden"]);
}

#[tokio::test]
async fn a_time_the_member_cannot_write_is_the_servers_at_push() {
    let world = World::new().await;
    // An administrator's guarded timestamp, in a field the member reads but
    // may not write.
    let mut reviewed = field("reviewed_at", FieldType::DateTime);
    reviewed.write_permission = Some("custom.accounts.review.write".into());
    add_field(&world, ACCOUNT, reviewed).await;
    automation(
        &world,
        ACCOUNT,
        before_save(
            "reviewed_once",
            Some("custom:tier = 'gold' && ISBLANK(custom:reviewed_at)"),
            "custom:reviewed_at",
            "NOW()",
        ),
    )
    .await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;

    world.client.transport().down.store(true, Ordering::Relaxed);
    let edited = world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    let on_device = edited.values.get("custom:reviewed_at").cloned();
    assert!(on_device.is_some(), "set on the device");
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    let report = world.sync().await;
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    // As documented (ADR 0041 §8): a device never pushes a value its member
    // may not write, so the server's automation sets its own time at push,
    // and nothing is labelled the device's.
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    let at_push = server.values.get("custom:reviewed_at").cloned();
    assert!(at_push.is_some(), "the server sets it: {server:?}");
    assert_ne!(at_push, on_device);
    assert!(device_clock_entries(&world, &account.public_id)
        .await
        .is_empty());
}

#[tokio::test]
async fn a_plugins_start_and_finish_times_cannot_be_made_read_only_today() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (described, _) = world.admin.describe(VISIT).await.expect("visit");
    let started = described.field(&fs("started_at")).expect("started at");
    let update: UpdateField = serde_json::from_value(json!({
        "expected_version": started.version,
        "write_permission": "fieldservice.times.write",
    }))
    .expect("update");
    // A plugin's fields are the plugin's: an administrator cannot change
    // their write permission yet, so Started at and Finished at stay
    // writable and keep the device's times (ADR 0041 §8).
    assert!(matches!(
        world
            .admin
            .update_field(VISIT, &fs("started_at"), update, context())
            .await,
        Err(ObjectError::Conflict("objects.plugin_owned"))
    ));
}

/// How many times the after-save automation `automation` acted.
async fn runs(world: &World, automation: &Automation) -> i64 {
    let pool = world.databases.pool(world.tenant).await.expect("pool");
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM automation_runs WHERE automation_id = ?1 AND outcome = 'succeeded'",
    )
    .bind(automation.id.to_string())
    .fetch_one(&pool)
    .await
    .expect("runs")
}

/// The values `field` took on `record`, oldest first, by its history.
async fn history_of(world: &World, object: &str, record: &str, field: &str) -> Vec<Value> {
    let mut entries = world
        .admin
        .record_history(object, record, None, Some(100))
        .await
        .expect("history")
        .0
        .entries;
    entries.sort_by_key(|entry| (entry.changed_at, entry.id));
    entries
        .into_iter()
        .filter(|entry| entry.field.as_deref() == Some(field))
        .filter_map(|entry| entry.new_value)
        .collect()
}

#[tokio::test]
async fn each_offline_status_change_reaches_the_server_as_its_own_update() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    let after_save = automation(
        &world,
        VISIT,
        json!({
            "name": "status_moved",
            "trigger": "update",
            "timing": "after_save",
            "condition": format!("ISCHANGED({})", fs("status")),
            "actions": [{
                "type": "update_related",
                "lookup": fs("job"),
                "values": [{"field": fs("instructions"), "formula": "'Visit moved'"}],
            }],
        }),
    )
    .await;
    world.sync().await;

    world.client.transport().down.store(true, Ordering::Relaxed);
    let status = fs("status");
    for (step, note) in [
        ("on_the_way", None),
        ("in_progress", Some("Gate code 4411")),
        ("done", None),
    ] {
        let mut values = json!({status.clone(): step});
        if let Some(note) = note {
            values[fs("completion_notes")] = json!(note);
        }
        world
            .edit(&world.device(), VISIT, &visit.public_id, values)
            .await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let on_device = world
        .on_device(VISIT, &visit.public_id)
        .await
        .expect("visit");
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    let report = world.sync().await;
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &status).await,
        vec![json!("on_the_way"), json!("in_progress"), json!("done")],
        "every step, in order"
    );
    assert_eq!(
        runs(&world, &after_save).await,
        3,
        "after-save runs per step"
    );
    let server = world.on_server(VISIT, &visit.public_id).await;
    for field in [
        fs("set_off_at"),
        fs("started_at"),
        fs("finished_at"),
        fs("completion_notes"),
    ] {
        assert_eq!(
            server.values.get(&field),
            on_device.values.get(&field),
            "{field}"
        );
    }
    // Each step's time is marked on its own step.
    let marks = device_clock_entries(&world, &visit.public_id).await;
    let fields: Vec<&Value> = marks.iter().map(|mark| &mark["fields"]).collect();
    assert_eq!(
        fields,
        vec![
            &json!([fs("set_off_at")]),
            &json!([fs("started_at")]),
            &json!([fs("finished_at")])
        ]
    );
    // The device ends with the server's copy, nothing left to send.
    let after = world.sync().await;
    assert!(after.pushed.is_empty(), "{after:?}");
    assert_eq!(
        world
            .on_device(VISIT, &visit.public_id)
            .await
            .expect("visit")
            .version,
        world.on_server(VISIT, &visit.public_id).await.version
    );
}

#[tokio::test]
async fn later_steps_wait_behind_a_first_step_that_conflicts() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    world.client.transport().down.store(true, Ordering::Relaxed);
    let status = fs("status");
    for step in ["on_the_way", "in_progress"] {
        world
            .edit(
                &world.device(),
                VISIT,
                &visit.public_id,
                json!({status.clone(): step}),
            )
            .await;
    }
    world
        .edit(
            &world.admin,
            VISIT,
            &visit.public_id,
            json!({status.clone(): "cancelled"}),
        )
        .await;
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world.client.transport().sent.lock().expect("sent").clear();
    let report = world.sync().await;
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    // Only the first step went, and conflicted; the second waits behind it
    // for the member's choice, so neither reached the server.
    let sent: Vec<Value> = world
        .client
        .transport()
        .sent
        .lock()
        .expect("sent")
        .iter()
        .filter(|operation| operation["id"] == json!(visit.public_id))
        .map(|operation| operation["values"][&status].clone())
        .collect();
    assert_eq!(sent, vec![json!("on_the_way")]);
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &status).await,
        vec![json!("cancelled")]
    );
    let pending = &report.conflicts[0];
    let conflict = pending
        .merge
        .conflicts
        .iter()
        .find(|conflict| conflict.field == status)
        .expect("status");
    assert_eq!(conflict.server, json!("cancelled"));
    assert_eq!(conflict.local, json!("in_progress"));
}

#[tokio::test]
async fn device_pins_are_asked_for_now_and_then() {
    let world = World::new().await;
    install_field_service(&world).await;
    visit_in(&world, 0, "Today").await;
    // The first sync takes definitions, so it asks.
    assert!(world.sync().await.pins_checked);
    // Nothing new: it does not ask again so soon.
    assert!(!world.sync().await.pins_checked);
    // A reconnect asks.
    world.client.reconnected();
    assert!(world.sync().await.pins_checked);
    assert!(!world.sync().await.pins_checked);
}

#[tokio::test]
async fn device_pins_are_asked_for_once_their_interval_passes() {
    let world = World::build(|client| client.with_pins_every(std::time::Duration::ZERO)).await;
    install_field_service(&world).await;
    world.sync().await;
    assert!(world.sync().await.pins_checked);
    assert!(world.sync().await.pins_checked);
}

#[tokio::test]
async fn failing_pins_never_stop_the_push_of_merged_edits() {
    let world = World::new().await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    // The member and the office change different fields of one record.
    world.client.transport().down.store(true, Ordering::Relaxed);
    world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:notes": "Called"}),
        )
        .await;
    world
        .edit(
            &world.admin,
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    world
        .client
        .transport()
        .no_pins
        .store(true, Ordering::Relaxed);
    world.client.reconnected();
    let report = world.sync().await;
    assert!(report.pins_checked);
    assert_eq!(report.pins_failed.as_deref(), Some("platform.unexpected"));
    assert!(!report.merged.is_empty(), "{report:?}");
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    assert_eq!(server.values.get("custom:notes"), Some(&json!("Called")));
    assert_eq!(server.values.get("custom:tier"), Some(&json!("gold")));
}

// --- Steps that cannot go as they are (ADR 0041 §8, after #488 review) -----

fn offline(world: &World) {
    world.client.transport().down.store(true, Ordering::Relaxed);
}

fn online(world: &World) {
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
}

/// Moves a visit's status on the device, one change per status.
async fn move_on_device(world: &World, visit: &str, statuses: &[&str]) {
    for status in statuses {
        world
            .edit(&world.device(), VISIT, visit, json!({fs("status"): status}))
            .await;
    }
}

/// No conflict for the member, and nothing refused but a version conflict
/// the sync settled itself.
fn clean(report: &SyncReport) {
    assert!(report.conflicts.is_empty(), "{report:?}");
    assert!(
        report.pushed.iter().all(|pushed| pushed
            .failed
            .iter()
            .all(|(_, _, code)| code == "records.version_conflict")),
        "{report:?}"
    );
}

#[tokio::test]
async fn a_lookup_set_between_steps_to_a_record_made_offline_reaches_the_server() {
    let world = World::new().await;
    install_field_service(&world).await;
    world
        .admin
        .set_object_permission(
            JOB,
            world.role,
            AccessFlags {
                read: true,
                create: true,
                edit: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("jobs");
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(&world, &visit.public_id, &["in_progress"]).await;
    let job = world
        .create(&world.device(), JOB, json!({"name": "Follow-up"}))
        .await;
    world
        .edit(
            &world.device(),
            VISIT,
            &visit.public_id,
            json!({fs("job"): job.public_id}),
        )
        .await;
    move_on_device(&world, &visit.public_id, &["done"]).await;
    online(&world);
    clean(&world.sync().await);

    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.values.get(&fs("job")), Some(&json!(job.public_id)));
    assert_eq!(server.values.get(&fs("status")), Some(&json!("done")));
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("in_progress"), json!("done")]
    );
}

#[tokio::test]
async fn an_owner_change_between_steps_reaches_the_server() {
    let world = World::new().await;
    install_field_service(&world).await;
    // A lead technician who keeps working on visits they hand over.
    world
        .admin
        .set_object_permission(
            VISIT,
            world.role,
            AccessFlags {
                read: true,
                create: true,
                edit: true,
                view_all: true,
                modify_all: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("lead");
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(&world, &visit.public_id, &["on_the_way"]).await;
    let office = world.admin.caller().user_id();
    let current = world
        .on_device(VISIT, &visit.public_id)
        .await
        .expect("visit");
    world
        .device()
        .change_owner(VISIT, &visit.public_id, office, current.version, context())
        .await
        .expect("handed over");
    move_on_device(&world, &visit.public_id, &["in_progress"]).await;
    online(&world);
    world.sync().await;

    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.owner_id, Some(office), "the hand-over went");
    assert_eq!(
        server.values.get(&fs("status")),
        Some(&json!("in_progress"))
    );
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("on_the_way"), json!("in_progress")]
    );
}

#[tokio::test]
async fn a_lost_answer_to_a_step_is_taken_from_the_servers_copy() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(
        &world,
        &visit.public_id,
        &["on_the_way", "in_progress", "done"],
    )
    .await;
    online(&world);
    // The first step reaches the server; its answer does not come back.
    world
        .client
        .transport()
        .lose_answer
        .store(true, Ordering::Relaxed);
    assert!(world.client.sync_once(context()).await.is_err());
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("on_the_way")]
    );

    clean(&world.sync().await);
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("on_the_way"), json!("in_progress"), json!("done")]
    );
}

#[tokio::test]
async fn a_lost_answer_held_as_a_conflict_is_released_once_taken() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(&world, &visit.public_id, &["on_the_way", "in_progress"]).await;
    online(&world);
    world
        .client
        .transport()
        .lose_answer
        .store(true, Ordering::Relaxed);
    assert!(world.client.sync_once(context()).await.is_err());
    // A device before this rule held the server's copy for review.
    let server = world.on_server(VISIT, &visit.public_id).await;
    let remote = RemoteRecord {
        public_id: server.public_id.clone(),
        name: server.name.clone(),
        notes: server.notes.clone(),
        owner_id: server.owner_id,
        values: server.values.clone().into_iter().collect(),
        version: server.version,
        created_at: server.created_at,
        created_by: server.created_by,
        updated_at: server.updated_at,
        updated_by: server.updated_by,
        touched_at: server.touched_at,
        archived_at: server.archived_at,
        deleted_at: server.deleted_at,
        deleted_by: server.deleted_by,
    };
    world
        .device()
        .hold_conflict(VISIT, &remote)
        .await
        .expect("held");

    clean(&world.sync().await);
    assert!(
        world
            .device()
            .held_conflicts()
            .await
            .expect("held")
            .is_empty(),
        "nothing left for the member to review"
    );
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("on_the_way"), json!("in_progress")]
    );
}

#[tokio::test]
async fn an_office_edit_to_another_field_keeps_the_steps() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(
        &world,
        &visit.public_id,
        &["on_the_way", "in_progress", "done"],
    )
    .await;
    world
        .edit(
            &world.admin,
            VISIT,
            &visit.public_id,
            json!({"name": "Today, front door"}),
        )
        .await;
    online(&world);
    clean(&world.sync().await);

    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.name, "Today, front door", "the office's edit stays");
    assert_eq!(server.values.get(&fs("status")), Some(&json!("done")));
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("on_the_way"), json!("in_progress"), json!("done")],
        "every step, though the server moved on"
    );
    // Each step kept its own device time.
    let marks = device_clock_entries(&world, &visit.public_id).await;
    let fields: Vec<&Value> = marks.iter().map(|mark| &mark["fields"]).collect();
    assert_eq!(
        fields,
        vec![
            &json!([fs("set_off_at")]),
            &json!([fs("started_at")]),
            &json!([fs("finished_at")])
        ]
    );
    let after = world.sync().await;
    assert!(after.pushed.is_empty(), "{after:?}");
    assert_eq!(
        world
            .on_device(VISIT, &visit.public_id)
            .await
            .expect("visit")
            .name,
        "Today, front door"
    );
}

#[tokio::test]
async fn a_step_answer_another_record_moved_on_still_sends_the_next_steps() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, item) = visit_in(&world, 0, "Today").await;
    // Ticking an item notes it on the visit, after the item is saved: the
    // visit moves past the version its step's answer gave.
    automation(
        &world,
        CHECKLIST_ITEM,
        json!({
            "name": "ticked",
            "trigger": "update",
            "timing": "after_save",
            "condition": format!("ISCHANGED({})", fs("done")),
            "actions": [{
                "type": "update_related",
                "lookup": fs("visit"),
                "values": [{"field": fs("completion_notes"), "formula": "'Ticked'"}],
            }],
        }),
    )
    .await;
    world.sync().await;

    offline(&world);
    move_on_device(&world, &visit.public_id, &["on_the_way"]).await;
    world
        .edit(
            &world.device(),
            CHECKLIST_ITEM,
            &item.public_id,
            json!({fs("done"): true}),
        )
        .await;
    move_on_device(&world, &visit.public_id, &["in_progress", "done"]).await;
    online(&world);
    clean(&world.sync().await);

    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.values.get(&fs("status")), Some(&json!("done")));
    assert_eq!(
        server.values.get(&fs("completion_notes")),
        Some(&json!("Ticked"))
    );
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("on_the_way"), json!("in_progress"), json!("done")]
    );
}

#[tokio::test]
async fn a_refused_step_goes_as_one_update_the_member_can_fix() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(
        &world,
        &visit.public_id,
        &["on_the_way", "in_progress", "done"],
    )
    .await;
    // The office asks for notes on any visit under way, while the device
    // is offline.
    world
        .admin
        .create_validation_rule(
            VISIT,
            CreateValidationRule {
                name: "notes_needed".into(),
                description: None,
                condition: format!(
                    "ISBLANK({}) && NOT(ISPICKVAL({}, 'scheduled'))",
                    fs("completion_notes"),
                    fs("status")
                ),
                message: "Add notes".into(),
                error_field: None,
                active: Some(true),
            },
            context(),
        )
        .await
        .expect("rule");
    online(&world);
    let report = world.sync().await;
    assert!(
        report.pushed.iter().any(|pushed| !pushed.failed.is_empty()),
        "the first step is refused: {report:?}"
    );
    // The member fixes the visit as it stands.
    world
        .edit(
            &world.device(),
            VISIT,
            &visit.public_id,
            json!({fs("completion_notes"): "Serviced"}),
        )
        .await;
    clean(&world.sync().await);
    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.values.get(&fs("status")), Some(&json!("done")));
    assert_eq!(
        server.values.get(&fs("completion_notes")),
        Some(&json!("Serviced"))
    );
}

#[tokio::test]
async fn a_step_answered_with_an_unchanged_version_goes_as_one_update() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(&world, &visit.public_id, &["on_the_way", "in_progress"]).await;
    let batch = world.device().push_queue().await.expect("queue");
    assert!(batch.operations[0].step_through.is_some());
    // An answer that leaves the version where it was, without the step.
    let server = world.on_server(VISIT, &visit.public_id).await;
    let remote = RemoteRecord {
        public_id: server.public_id.clone(),
        name: server.name.clone(),
        notes: server.notes.clone(),
        owner_id: server.owner_id,
        values: server.values.clone().into_iter().collect(),
        version: server.version,
        created_at: server.created_at,
        created_by: server.created_by,
        updated_at: server.updated_at,
        updated_by: server.updated_by,
        touched_at: server.touched_at,
        archived_at: server.archived_at,
        deleted_at: server.deleted_at,
        deleted_by: server.deleted_by,
    };
    let answers = BTreeMap::from([(
        batch.operations[0].operation.reference().to_owned(),
        PushAnswer::Done(Box::new(remote)),
    )]);
    world
        .device()
        .take_push_answers(&batch, &answers, context())
        .await
        .expect("answers");
    // It is not sent again as it was: the changes go as one update.
    let again = world.device().push_queue().await.expect("queue");
    assert_eq!(again.operations.len(), 1);
    assert_eq!(again.operations[0].step_through, None);
    online(&world);
    clean(&world.sync().await);
    assert_eq!(
        world
            .on_server(VISIT, &visit.public_id)
            .await
            .values
            .get(&fs("status")),
        Some(&json!("in_progress"))
    );
}

#[tokio::test]
async fn a_marker_naming_a_hidden_field_answers_as_one_naming_no_field() {
    let world = World::new().await;
    let mut reviewed = field("reviewed_at", FieldType::DateTime);
    reviewed.read_permission = Some("custom.accounts.review.read".into());
    add_field(&world, ACCOUNT, reviewed).await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let mut answers = Vec::new();
    for named in ["custom:reviewed_at", "custom:nothing_here"] {
        let outcome = device_push(
            &world,
            json!({
                "method": "update",
                "reference": "r0",
                "object": ACCOUNT,
                "id": account.public_id,
                "expected_version": account.version,
                "values": {"custom:tier": "gold"},
                "device_clock": {"fields": [named], "sent_at": "2026-12-22T10:00:00Z"},
            }),
        )
        .await;
        answers.push(format!("{outcome:?}"));
    }
    assert!(
        answers[0].contains(device_clock::DEVICE_CLOCK_INVALID),
        "{answers:?}"
    );
    assert_eq!(answers[0], answers[1], "a hidden field is not told apart");
}

#[tokio::test]
async fn automations_chained_by_their_conditions_end_where_an_online_save_does() {
    let world = World::new().await;
    // Run by name: the first sets c from b, the second b from a.
    automation(
        &world,
        ACCOUNT,
        before_save("a_b_to_c", Some("custom:tier = 'b'"), "custom:tier", "'c'"),
    )
    .await;
    automation(
        &world,
        ACCOUNT,
        before_save("b_a_to_b", Some("custom:tier = 'a'"), "custom:tier", "'b'"),
    )
    .await;
    let online_save = world
        .create(&world.member, ACCOUNT, json!({"name": "Online"}))
        .await;
    let online_save = world
        .edit(
            &world.member,
            ACCOUNT,
            &online_save.public_id,
            json!({"custom:tier": "a"}),
        )
        .await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Offline"}))
        .await;
    world.sync().await;

    offline(&world);
    world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "a"}),
        )
        .await;
    online(&world);
    clean(&world.sync().await);
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &account.public_id).await),
        tier(&online_save),
        "the server ends where an online save does"
    );
}

#[tokio::test]
async fn device_pins_count_their_interval_by_the_wall_clock() {
    let now = Arc::new(std::sync::Mutex::new(std::time::SystemTime::now()));
    let read = now.clone();
    let world = World::build(move |client| {
        client.with_wall_clock(Arc::new(move || *read.lock().expect("clock")))
    })
    .await;
    install_field_service(&world).await;
    assert!(world.sync().await.pins_checked);
    assert!(!world.sync().await.pins_checked);
    // The phone slept for sixteen minutes.
    *now.lock().expect("clock") += std::time::Duration::from_secs(16 * 60);
    assert!(world.sync().await.pins_checked);
    assert!(!world.sync().await.pins_checked);
    // A clock set back asks rather than waits.
    *now.lock().expect("clock") -= std::time::Duration::from_secs(60 * 60);
    assert!(world.sync().await.pins_checked);
}

#[tokio::test]
async fn an_assistant_step_never_marks_the_members_earlier_step() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    // The member starts the visit; the assistant finishes it.
    move_on_device(&world, &visit.public_id, &["in_progress"]).await;
    let assistant = world
        .device()
        .as_ref()
        .clone()
        .with_assistant_marker(AssistantMarker {
            assistant: Assistant::Siri,
            quick_action: None,
        });
    world
        .edit(
            &assistant,
            VISIT,
            &visit.public_id,
            json!({fs("status"): "done"}),
        )
        .await;
    let batch = world.device().push_queue().await.expect("queue");
    let first = &batch.operations[0];
    assert!(first.step_through.is_some(), "{first:?}");
    assert_eq!(
        first.operation.assistant(),
        None,
        "the member's own step is not the assistant's"
    );
}

#[tokio::test]
async fn a_queue_without_each_changes_values_goes_as_one_update() {
    let world = World::new().await;
    install_field_service(&world).await;
    let (_, visit, _) = visit_in(&world, 0, "Today").await;
    world.sync().await;

    offline(&world);
    move_on_device(
        &world,
        &visit.public_id,
        &["on_the_way", "in_progress", "done"],
    )
    .await;
    // A queue made before each change's values were kept.
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
    sqlx::query("DELETE FROM replica_change_values")
        .execute(&pool)
        .await
        .expect("cleared");
    online(&world);
    clean(&world.sync().await);
    let server = world.on_server(VISIT, &visit.public_id).await;
    assert_eq!(server.values.get(&fs("status")), Some(&json!("done")));
    assert!(server.values.contains_key(&fs("started_at")));
    assert_eq!(
        history_of(&world, VISIT, &visit.public_id, &fs("status")).await,
        vec![json!("done")],
        "nothing lost: the record goes as one update"
    );
}

// --- A time set once: `IF(ISBLANK(f), NOW(), f)` (ADR 0041 §8) -------------

const GUARDED_START: &str = "IF(ISBLANK(custom:started_at), NOW(), custom:started_at)";

/// Accounts with a start time their automation sets once, when the tier
/// says it started, written in the guarded form.
async fn guarded_start(world: &World) {
    add_field(world, ACCOUNT, field("started_at", FieldType::DateTime)).await;
    automation(
        world,
        ACCOUNT,
        before_save(
            "stamp_start",
            Some("custom:tier = 'started'"),
            "custom:started_at",
            GUARDED_START,
        ),
    )
    .await;
}

#[tokio::test]
async fn a_time_set_once_offline_is_the_devices_and_stays() {
    let world = World::new().await;
    guarded_start(&world).await;
    let account = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let report = world.sync().await;
    assert!(
        report
            .definitions
            .expect("definitions")
            .automations
            .contains(&format!("{ACCOUNT}.stamp_start")),
        "the device runs the guarded stamp"
    );

    offline(&world);
    let started = world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "started"}),
        )
        .await;
    let tapped = started
        .values
        .get("custom:started_at")
        .cloned()
        .expect("the device sets the time when the member taps");
    // A later change on the device leaves it where it was.
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    let later = world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"name": "Acme Ltd"}),
        )
        .await;
    assert_eq!(later.values.get("custom:started_at"), Some(&tapped));

    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
    online(&world);
    clean(&world.sync().await);
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    assert_eq!(
        server.values.get("custom:started_at"),
        Some(&tapped),
        "the server keeps the time the member tapped"
    );
    let marks = device_clock_entries(&world, &account.public_id).await;
    assert!(
        marks
            .iter()
            .any(|mark| mark["fields"] == json!(["custom:started_at"])),
        "labelled as the device's: {marks:?}"
    );
}

#[tokio::test]
async fn a_time_set_once_already_on_the_server_stays_the_servers() {
    let world = World::new().await;
    guarded_start(&world).await;
    let account = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:started_at": "2026-01-05T09:00:00Z"}),
        )
        .await;
    world.sync().await;

    offline(&world);
    world
        .edit(
            &world.device(),
            ACCOUNT,
            &account.public_id,
            json!({"custom:tier": "started"}),
        )
        .await;
    online(&world);
    clean(&world.sync().await);
    let server = world.on_server(ACCOUNT, &account.public_id).await;
    assert_eq!(server.values.get("custom:tier"), Some(&json!("started")));
    assert_eq!(
        server.values.get("custom:started_at"),
        account.values.get("custom:started_at"),
        "the server's own time stays"
    );
    let marks = device_clock_entries(&world, &account.public_id).await;
    assert!(
        marks.iter().all(|mark| mark["fields"]
            .as_array()
            .is_none_or(|fields| !fields.contains(&json!("custom:started_at")))),
        "nothing labelled: {marks:?}"
    );
}

#[tokio::test]
async fn only_the_exact_set_once_form_runs_on_the_device() {
    let world = World::new().await;
    add_field(&world, ACCOUNT, field("started_at", FieldType::DateTime)).await;
    add_field(&world, ACCOUNT, field("other_at", FieldType::DateTime)).await;
    add_field(&world, ACCOUNT, field("third_at", FieldType::DateTime)).await;
    add_field(&world, ACCOUNT, field("fourth_at", FieldType::DateTime)).await;
    for (name, field, formula) in [
        // The exact form, and the same spelled differently.
        ("exact", "custom:started_at", GUARDED_START),
        (
            "spelled",
            "custom:fourth_at",
            "if( isblank( custom:fourth_at ) , now() , custom:fourth_at )",
        ),
        // A different field in the guard.
        (
            "other_guard",
            "custom:other_at",
            "IF(ISBLANK(custom:third_at), NOW(), custom:other_at)",
        ),
        // Not NOW() itself.
        (
            "later",
            "custom:third_at",
            "IF(ISBLANK(custom:third_at), NOW() + 1, custom:third_at)",
        ),
    ] {
        automation(&world, ACCOUNT, before_save(name, None, field, formula)).await;
    }
    let mut names: Vec<String> = world
        .member
        .replica_automations(ACCOUNT)
        .await
        .expect("listed")
        .into_iter()
        .map(|automation| automation.name)
        .collect();
    names.sort();
    assert_eq!(names, vec!["exact", "spelled"]);
}

/// Changes `field` of the account object on the server.
async fn change_field(world: &World, field: &str, change: Value) {
    let (object, _) = world.admin.describe(ACCOUNT).await.expect("describe");
    let version = object.field(field).expect("field").version;
    let mut change = change;
    change["expected_version"] = json!(version);
    world
        .admin
        .update_field(
            ACCOUNT,
            field,
            serde_json::from_value(change).expect("change"),
            context(),
        )
        .await
        .expect("field changed");
}

/// What the device's own definition says of `field`: read-only, its write
/// permission, and whether the member may change it. `None` once the device
/// no longer defines the field.
async fn device_field(world: &World, field: &str) -> Option<(bool, Option<String>, bool)> {
    let (object, _, access) = world
        .device()
        .describe_with_field_access(ACCOUNT)
        .await
        .expect("device definition");
    let definition = object.field(field)?;
    Some((
        definition.read_only,
        definition.write_permission.clone(),
        access.get(field).is_some_and(|access| access.edit),
    ))
}

fn not_writable(result: Result<Record, ObjectError>) -> bool {
    matches!(
        result,
        Err(ObjectError::Refused("records.field_not_writable", _))
    )
}

async fn device_edit(world: &World, id: &str, values: Value) -> Result<Record, ObjectError> {
    let current = world
        .device()
        .get_record(ACCOUNT, id, true)
        .await
        .expect("record");
    world
        .device()
        .update_record(ACCOUNT, id, current.version, &body(values), context())
        .await
}

/// A field made read-only on the server is read-only on the device after
/// the next sync, and editable again once the server says so.
#[tokio::test]
async fn a_field_made_read_only_reaches_the_device() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((false, None, true))
    );

    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    let report = world.sync().await;
    let applied = report.definitions.expect("definitions taken");
    assert!(
        applied
            .fields
            .contains(&"custom:account.custom:tier".to_owned()),
        "{applied:?}"
    );
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((true, None, false))
    );
    assert!(not_writable(
        device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"})).await
    ));

    change_field(&world, "custom:tier", json!({"read_only": false})).await;
    world.sync().await;
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((false, None, true))
    );
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("editable again");
}

/// A write permission set, changed and removed on the server follows to the
/// device each time.
#[tokio::test]
async fn a_fields_write_permission_reaches_the_device() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;

    change_field(
        &world,
        "custom:tier",
        json!({"write_permission": "pricing.tier.write"}),
    )
    .await;
    assert!(world.sync().await.definitions.is_some());
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((false, Some("pricing.tier.write".into()), false))
    );
    assert!(not_writable(
        device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"})).await
    ));

    change_field(
        &world,
        "custom:tier",
        json!({"write_permission": "pricing.tier.change"}),
    )
    .await;
    assert!(world.sync().await.definitions.is_some());
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((false, Some("pricing.tier.change".into()), false))
    );
    // The same replica, read by a member who holds the new permission.
    let holder = ObjectService::new(
        world.store.clone(),
        caller(
            world.device_tenant,
            world.member_id,
            &["pricing.tier.change"],
            world.device().caller().role_ids(),
        ),
    )
    .with_replica();
    let (_, _, access) = holder
        .describe_with_field_access(ACCOUNT)
        .await
        .expect("holder");
    assert!(access["custom:tier"].edit);

    change_field(&world, "custom:tier", json!({"write_permission": null})).await;
    assert!(world.sync().await.definitions.is_some());
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((false, None, true))
    );
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("writable again");
}

/// A read permission the member lacks takes the field off the device: the
/// replica retires its definition, so no read shows its value and no write
/// names it.
#[tokio::test]
async fn a_field_made_unreadable_leaves_the_device_with_its_values() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire", "custom:notes": "Back door"}),
        )
        .await;
    world.sync().await;
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("Sapphire")
    );

    change_field(
        &world,
        "custom:tier",
        json!({"read_permission": "pricing.tier.read"}),
    )
    .await;
    assert!(world.sync().await.definitions.is_some());
    assert_eq!(device_field(&world, "custom:tier").await, None);
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(tier(&held), None);
    assert_eq!(held.values.get("custom:notes"), Some(&json!("Back door")));
    assert!(
        device_edit(&world, &acme.public_id, json!({"custom:tier": "x"}))
            .await
            .is_err()
    );

    // Not even a member who holds the permission reads it from this
    // replica: the device no longer defines the field.
    let holder = ObjectService::new(
        world.store.clone(),
        caller(
            world.device_tenant,
            world.member_id,
            &["pricing.tier.read"],
            world.device().caller().role_ids(),
        ),
    )
    .with_replica();
    let held = holder
        .get_record(ACCOUNT, &acme.public_id, true)
        .await
        .expect("held");
    assert_eq!(tier(&held), None);

    // Nothing in the replica's file still holds the value.
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
    let data: Vec<String> = sqlx::query_scalar("SELECT data FROM records")
        .fetch_all(&pool)
        .await
        .expect("records");
    assert!(
        data.iter().all(|data| !data.contains("Sapphire")),
        "{data:?}"
    );

    // The server's value moves while the member cannot read it, and the
    // device takes the record without it.
    let reader = ObjectService::new(
        world.store.clone(),
        caller(
            world.tenant,
            Uuid::now_v7(),
            &[RECORDS_MODIFY_ALL_PERMISSION, "pricing.tier.read"],
            &[],
        ),
    );
    world
        .edit(
            &reader,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Ruby"}),
        )
        .await;
    world.sync().await;

    // Readable again, the field comes back with the server's values, though
    // no record's version moved.
    change_field(&world, "custom:tier", json!({"read_permission": null})).await;
    let report = world.sync().await;
    assert!(report.definitions.is_some());
    assert_eq!(
        device_field(&world, "custom:tier").await,
        Some((false, None, true))
    );
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("Ruby")
    );
    assert!(world
        .device()
        .pending_record_loads()
        .await
        .expect("loads")
        .is_empty());
}

/// The member's `kept` draft of the unsent edits handed back from `id`.
async fn returned_draft(world: &World, id: &str) -> Option<platform_objects::LocalDraft> {
    let key = platform_objects::returned_draft_key(ACCOUNT, id);
    world
        .device()
        .local_drafts()
        .await
        .expect("drafts")
        .into_iter()
        .find(|draft| draft.key == key)
}

async fn returned_notices(world: &World) -> i64 {
    world
        .device()
        .local_draft_notices()
        .await
        .expect("notices")
        .returned
}

fn requests_sent(world: &World) -> usize {
    world.client.transport().sent.lock().expect("sent").len()
}

/// An offline edit to a field made read-only before it was pushed never
/// reaches the server, and is handed back to the member (ADR 0024 §3): the
/// record on the device shows the server's value again, what the member
/// typed is kept as their draft, and they are told once. The record's
/// other change is sent as before. Nothing of the edit is sent later, not
/// even once the field can be changed again.
#[tokio::test]
async fn an_offline_edit_to_a_field_since_made_read_only_is_handed_back() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:tier": "gold", "custom:notes": "Back door"}),
    )
    .await
    .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;

    let report = world.sync().await;
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    let sent = world.client.transport().sent.lock().expect("sent").clone();
    assert!(
        !serde_json::to_string(&sent)
            .expect("sent")
            .contains("custom:tier"),
        "{sent:?}"
    );
    let server = world.on_server(ACCOUNT, &acme.public_id).await;
    assert_eq!(tier(&server), Some("silver"));
    assert_eq!(server.values.get("custom:notes"), Some(&json!("Back door")));
    // The device shows what the server has.
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(tier(&held), Some("silver"));
    assert_eq!(held.values.get("custom:notes"), Some(&json!("Back door")));
    // What the member typed is theirs to read, and only that.
    let draft = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(draft.kind, KEPT_DRAFT_KIND);
    assert_eq!(draft.document["kept"]["reason"], "not_writable");
    let kept = &draft.document["kept"]["values"];
    assert_eq!(kept["custom:tier"]["value"], "gold");
    assert_eq!(kept.as_object().map(Map::len), Some(1), "{kept}");
    let text = draft.document.to_string();
    for other in ["silver", "Back door", "Acme"] {
        assert!(!text.contains(other), "{other} in {text}");
    }
    assert_eq!(returned_notices(&world).await, 1);
    assert!(not_writable(
        device_edit(&world, &acme.public_id, json!({"custom:tier": "platinum"})).await
    ));

    // Counted once, however many syncs follow.
    let sent = requests_sent(&world);
    world.sync().await;
    world.sync().await;
    assert_eq!(returned_notices(&world).await, 1);
    assert_eq!(requests_sent(&world), sent);

    // The field can be changed again: the edit handed back stays with the
    // member, and nothing is sent for them.
    change_field(&world, "custom:tier", json!({"read_only": false})).await;
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(report.pushed.is_empty(), "{report:?}");
    assert_eq!(requests_sent(&world), sent);
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("silver")
    );
    assert!(world.device().push_queue().await.expect("queue").is_empty());
    assert!(returned_draft(&world, &acme.public_id).await.is_some());
    assert_eq!(returned_notices(&world).await, 1);
    // The member makes the change again themselves, and it goes.
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("editable again");
    world.sync().await;
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("gold")
    );
}

/// The field was the record's only unsent change: nothing is sent, the
/// device shows the server's value, and the edit is the member's draft.
#[tokio::test]
async fn a_lone_edit_to_a_field_made_read_only_is_handed_back() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;

    let report = world.sync().await;
    assert!(report.pushed.is_empty(), "{report:?}");
    assert_eq!(requests_sent(&world), 0);
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("silver")
    );
    let draft = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(
        draft.document["kept"]["values"]["custom:tier"]["value"],
        "gold"
    );
    assert_eq!(returned_notices(&world).await, 1);
    assert!(world.device().push_queue().await.expect("queue").is_empty());
    // The office's later change to the record arrives as to any record
    // with nothing to send.
    world
        .edit(
            &world.admin,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:notes": "Called"}),
        )
        .await;
    let report = world.sync().await;
    assert!(report.conflicts.is_empty(), "{report:?}");
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:notes"), Some(&json!("Called")));
    assert_eq!(tier(&held), Some("silver"));
    assert_eq!(returned_notices(&world).await, 1);
}

/// The server changed the field too before it was made read-only: the
/// device ends on the server's current value, with no conflict to review,
/// since the member has no say over the field any more.
#[tokio::test]
async fn an_edit_handed_back_leaves_the_servers_newer_value_and_no_conflict() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");
    world
        .edit(
            &world.admin,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "platinum"}),
        )
        .await;
    // Held for the member's review while they may still change the field.
    let report = world.sync().await;
    assert_eq!(report.conflicts.len(), 1, "{report:?}");
    assert_eq!(
        world
            .device()
            .held_conflicts()
            .await
            .expect("conflicts")
            .len(),
        1
    );

    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    let report = world.sync().await;
    assert!(report.conflicts.is_empty(), "{report:?}");
    assert!(world
        .device()
        .held_conflicts()
        .await
        .expect("conflicts")
        .is_empty());
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("platinum")
    );
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("platinum")
    );
    let draft = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(
        draft.document["kept"]["values"]["custom:tier"]["value"],
        "gold"
    );
    assert!(!draft.document.to_string().contains("platinum"));
    assert_eq!(returned_notices(&world).await, 1);
}

/// A record made on the device that has not reached the server: the value
/// typed into a field since made read-only is left out of the create, as
/// before, and is handed back rather than lost when the server's answer
/// replaces the device's copy.
#[tokio::test]
async fn a_new_records_value_for_a_field_made_read_only_is_handed_back() {
    let world = World::new().await;
    world.sync().await;
    let made = world
        .device()
        .create_record(
            ACCOUNT,
            &body(json!({"name": "Made offline", "custom:tier": "gold"})),
            context(),
        )
        .await
        .expect("offline create");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;

    world.sync().await;
    let server = world.on_server(ACCOUNT, &made.public_id).await;
    assert_eq!(server.name, "Made offline");
    assert_eq!(tier(&server), None);
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &made.public_id)
                .await
                .expect("held")
        ),
        None
    );
    let draft = returned_draft(&world, &made.public_id)
        .await
        .expect("handed back");
    let kept = &draft.document["kept"]["values"];
    assert_eq!(kept["custom:tier"]["value"], "gold");
    assert_eq!(kept.as_object().map(Map::len), Some(1), "{kept}");
    assert_eq!(returned_notices(&world).await, 1);
}

/// Two fields of one record handed back at different times are one draft,
/// and the record is counted once while the member has not seen the notice.
#[tokio::test]
async fn edits_handed_back_from_one_record_share_a_draft() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    world.sync().await;
    let first = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");

    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:notes": "Back door"}),
    )
    .await
    .expect("offline edit");
    change_field(&world, "custom:notes", json!({"read_only": true})).await;
    world.sync().await;
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1, "{drafts:?}");
    assert_eq!(drafts[0].id, first.id);
    let kept = &drafts[0].document["kept"]["values"];
    assert_eq!(kept["custom:tier"]["value"], "gold");
    assert_eq!(kept["custom:notes"]["value"], "Back door");
    assert_eq!(returned_notices(&world).await, 1);
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(tier(&held), Some("silver"));
    assert!(held.values.get("custom:notes").is_none_or(Value::is_null));
    assert_eq!(requests_sent(&world), 0);
}

async fn seen_returned(world: &World) {
    let returned = returned_notices(world).await;
    world
        .device()
        .acknowledge_local_draft_notices(LocalDraftNotices {
            returned,
            ..LocalDraftNotices::default()
        })
        .await
        .expect("seen");
}

/// A field handed back a second time holds the later value: the draft
/// keeps one value a field, the last the member typed. Once the member
/// has seen the notice, a record handed back again is counted again.
#[tokio::test]
async fn a_field_handed_back_again_keeps_the_later_value_and_is_told_again_once_seen() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    world.sync().await;
    let first = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(returned_notices(&world).await, 1);
    seen_returned(&world).await;
    assert_eq!(returned_notices(&world).await, 0);

    change_field(&world, "custom:tier", json!({"read_only": false})).await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "platinum"}))
        .await
        .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    world.sync().await;
    let second = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(second.id, first.id);
    let kept = &second.document["kept"]["values"];
    assert_eq!(kept["custom:tier"]["value"], "platinum");
    assert_eq!(kept.as_object().map(Map::len), Some(1), "{kept}");
    // Its time, which the expiry counts from, is the later hand-back's.
    assert!(second.changed_at > first.changed_at, "{second:?}");
    assert_eq!(returned_notices(&world).await, 1);
    assert_eq!(requests_sent(&world), 0);
}

/// A value a before-save automation set on the device is not something
/// the member typed (ADR 0024 §3): when its field is one they may not
/// write, it goes back to the server's value with no draft and no notice.
#[tokio::test]
async fn a_value_an_automation_set_is_never_handed_back_as_the_members() {
    let world = World::new().await;
    let mut discount = field("discount", FieldType::Text);
    discount.write_permission = Some("custom.accounts.discount.write".into());
    add_field(&world, ACCOUNT, discount).await;
    automation(
        &world,
        ACCOUNT,
        before_save(
            "discount_for_gold",
            Some("custom:tier = 'gold'"),
            "custom:discount",
            "'ten percent'",
        ),
    )
    .await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    world.client.transport().down.store(true, Ordering::Relaxed);
    let edited = device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");
    assert_eq!(
        edited.values.get("custom:discount"),
        Some(&json!("ten percent")),
        "set on the device"
    );
    // A record made on the device, with the same automation at work.
    let made = world
        .device()
        .create_record(
            ACCOUNT,
            &body(json!({"name": "Made offline", "custom:tier": "gold"})),
            context(),
        )
        .await
        .expect("offline create");
    assert_eq!(
        made.values.get("custom:discount"),
        Some(&json!("ten percent"))
    );
    world
        .client
        .transport()
        .down
        .store(false, Ordering::Relaxed);
    // Any definition moving makes the device take them again.
    change_field(&world, "custom:notes", json!({"label": "Site notes"})).await;

    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert!(drafts.is_empty(), "{drafts:?}");
    assert_eq!(returned_notices(&world).await, 0);
    // The member's own change went; the server's automation set its value.
    for id in [&acme.public_id, &made.public_id] {
        let server = world.on_server(ACCOUNT, id).await;
        assert_eq!(tier(&server), Some("gold"));
        assert_eq!(
            server.values.get("custom:discount"),
            Some(&json!("ten percent"))
        );
        let held = world.on_device(ACCOUNT, id).await.expect("held");
        assert_eq!(
            held.values.get("custom:discount"),
            Some(&json!("ten percent"))
        );
    }
}

/// A default the device filled in on a record it made is not something
/// the member typed: a picklist's default option, as the server fills it
/// too. A value they chose themselves is handed back.
#[tokio::test]
async fn a_default_the_device_filled_in_is_not_handed_back() {
    let world = World::new().await;
    let mut grade = field("grade", FieldType::Picklist);
    grade.options = serde_json::from_value(json!([
        {"value": "standard", "label": "Standard", "default": true},
        {"value": "premium", "label": "Premium"},
    ]))
    .expect("options");
    add_field(&world, ACCOUNT, grade).await;
    world.sync().await;
    let defaulted = world
        .device()
        .create_record(ACCOUNT, &body(json!({"name": "Defaulted"})), context())
        .await
        .expect("offline create");
    assert_eq!(
        defaulted.values.get("custom:grade"),
        Some(&json!("standard"))
    );
    let chosen = world
        .device()
        .create_record(
            ACCOUNT,
            &body(json!({"name": "Chosen", "custom:grade": "premium"})),
            context(),
        )
        .await
        .expect("offline create");
    change_field(&world, "custom:grade", json!({"read_only": true})).await;

    world.sync().await;
    assert!(returned_draft(&world, &defaulted.public_id).await.is_none());
    let draft = returned_draft(&world, &chosen.public_id)
        .await
        .expect("handed back");
    assert_eq!(
        draft.document["kept"]["values"]["custom:grade"]["value"],
        "premium"
    );
    assert_eq!(returned_notices(&world).await, 1);
    // The server filled its own default in both.
    for id in [&defaulted.public_id, &chosen.public_id] {
        let server = world.on_server(ACCOUNT, id).await;
        assert_eq!(server.values.get("custom:grade"), Some(&json!("standard")));
    }
}

/// The replica's tables refuse a stored change that is not JSON. One that
/// is JSON of another shape, which nothing here can read, stops no
/// definitions from arriving, and the edit beside it is still handed back
/// as the member's.
#[tokio::test]
async fn a_stored_change_nothing_can_read_fails_no_definitions() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
    for (statement, refused) in [
        ("UPDATE replica_change_values SET change = 'not json'", true),
        ("UPDATE record_changes SET fields = 'not json'", true),
        ("UPDATE replica_change_values SET change = '[]'", false),
    ] {
        let outcome = sqlx::query(statement).execute(&pool).await;
        assert_eq!(outcome.is_err(), refused, "{statement}: {outcome:?}");
    }
    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    // The push after them cannot read the spoiled change, and says so;
    // the definitions are in by then.
    let _ = world.client.sync_once(context()).await;
    let draft = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(
        draft.document["kept"]["values"]["custom:tier"]["value"],
        "gold"
    );
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("silver")
    );
    // The same holds when the field then leaves the device.
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    // The push after them cannot read the spoiled change, and says so;
    // the definitions are in by then.
    let _ = world.client.sync_once(context()).await;
    assert!(returned_draft(&world, &acme.public_id).await.is_none());
}

/// The whole-record case, as it is today and not changed here: a member
/// who loses the right to edit an object still holds their unsent edits to
/// its records. The device refuses further edits, but the queued one is
/// sent at every sync, refused by the server each time, and named only in
/// the sync's report: the record goes on showing the member's value and
/// nothing is handed back or counted (roadmap, G5 follow-ups).
#[tokio::test]
async fn an_unsent_edit_to_an_object_the_member_may_no_longer_edit_still_waits_untold() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:notes": "Back door"}),
    )
    .await
    .expect("offline edit");
    world
        .admin
        .set_object_permission(
            ACCOUNT,
            world.role,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("read only");

    for _ in 0..2 {
        let report = world.sync().await;
        let failed: Vec<&(String, String, String)> = report
            .pushed
            .iter()
            .flat_map(|pushed| pushed.failed.iter())
            .collect();
        assert_eq!(failed.len(), 1, "{report:?}");
        assert_eq!(failed[0].2, "auth.permission_denied", "{report:?}");
    }
    assert!(matches!(
        device_edit(&world, &acme.public_id, json!({"custom:notes": "Again"})).await,
        Err(ObjectError::PermissionDenied)
    ));
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:notes"), Some(&json!("Back door")));
    let server = world.on_server(ACCOUNT, &acme.public_id).await;
    assert!(server.values.get("custom:notes").is_none_or(Value::is_null));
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
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!((notices.returned, notices.kept, notices.dropped), (0, 0, 0));
    assert!(world
        .device()
        .local_drafts()
        .await
        .expect("drafts")
        .is_empty());
}

/// A field the member may no longer read follows its own rule (ADR 0024
/// §4): the unsent edit goes with the field and is counted as dropped,
/// never handed back or kept. An edit already handed back goes the same
/// way when the field then becomes unreadable.
#[tokio::test]
async fn an_unreadable_fields_edit_is_dropped_not_handed_back() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    let other = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Other", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "Emerald"}))
        .await
        .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_only": true})).await;
    world.sync().await;
    assert!(returned_draft(&world, &acme.public_id).await.is_some());
    assert!(!replica_cells_holding(&world, "Emerald").await.is_empty());

    // Unreadable and unwritable at once, with another edit unsent.
    change_field(&world, "custom:tier", json!({"read_only": false})).await;
    world.sync().await;
    device_edit(&world, &other.public_id, json!({"custom:tier": "Topaz"}))
        .await
        .expect("offline edit");
    change_field(
        &world,
        "custom:tier",
        json!({"read_permission": TIER_READ, "read_only": true}),
    )
    .await;
    world.sync().await;
    for gem in ["Emerald", "Topaz"] {
        let cells = replica_cells_holding(&world, gem).await;
        assert!(cells.is_empty(), "{gem} is still held in {cells:?}");
    }
    assert!(returned_draft(&world, &other.public_id).await.is_none());
    // The draft that held nothing but the field's value is gone with it:
    // an empty one would go on announcing a change with nothing to show.
    assert!(returned_draft(&world, &acme.public_id).await.is_none());
    assert!(world
        .device()
        .local_drafts()
        .await
        .expect("drafts")
        .is_empty());
    let notices = world.device().local_draft_notices().await.expect("notices");
    // One record handed back earlier; then one unsent change and one
    // draft's value went with the field.
    assert_eq!((notices.returned, notices.dropped), (1, 2), "{notices:?}");
    let server = privileged(&world, &[TIER_READ])
        .get_record(ACCOUNT, &other.public_id, true)
        .await
        .expect("server record");
    assert_eq!(tier(&server), Some("silver"));
}

/// Every cell of the replica's file that holds `needle`, as `table.column`.
async fn replica_cells_holding(world: &World, needle: &str) -> Vec<String> {
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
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
    found
}

fn remote_of(record: &Record) -> RemoteRecord {
    RemoteRecord {
        public_id: record.public_id.clone(),
        name: record.name.clone(),
        notes: record.notes.clone(),
        owner_id: record.owner_id,
        values: record.values.clone().into_iter().collect(),
        version: record.version,
        created_at: record.created_at,
        created_by: record.created_by,
        updated_at: record.updated_at,
        updated_by: record.updated_by,
        touched_at: record.touched_at,
        archived_at: record.archived_at,
        deleted_at: record.deleted_at,
        deleted_by: record.deleted_by,
    }
}

/// A server member who holds `permissions` and may change every record.
fn privileged(world: &World, permissions: &[&str]) -> ObjectService {
    let mut held = vec![RECORDS_MODIFY_ALL_PERMISSION];
    held.extend(permissions);
    ObjectService::new(
        world.store.clone(),
        caller(world.tenant, Uuid::now_v7(), &held, &[]),
    )
}

const TIER_READ: &str = "pricing.tier.read";

/// Nothing of a field the member may no longer read stays in the replica's
/// file (ADR 0024 §4): not its values in the records, their merge bases,
/// the queued changes, a held conflict, history, the search terms, the
/// index rows or the member's drafts.
#[tokio::test]
async fn nothing_of_a_field_made_unreadable_stays_in_the_replica() {
    let world = World::new().await;
    let (object, _) = world.admin.describe(ACCOUNT).await.expect("describe");
    world
        .admin
        .update_object(
            ACCOUNT,
            serde_json::from_value(json!({
                "expected_version": object.version, "track_history": true,
            }))
            .expect("change"),
            context(),
        )
        .await
        .expect("tracked object");
    change_field(
        &world,
        "custom:tier",
        json!({"track_history": true, "searchable": true}),
    )
    .await;
    // A formula over the field is hidden with it.
    let mut copy = field("tier_copy", FieldType::Formula);
    copy.formula = Some("custom:tier".into());
    copy.formula_type = Some(FieldType::Text);
    world
        .admin
        .create_field(ACCOUNT, copy, context())
        .await
        .expect("formula");
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire", "custom:notes": "Back door"}),
        )
        .await;
    world.sync().await;
    assert!(device_field(&world, "custom:tier_copy").await.is_some());

    // The member's unsent edit: a merge base (Sapphire), a queued change
    // with its values (Emerald), a history entry, an index row and search
    // terms.
    device_edit(&world, &acme.public_id, json!({"custom:tier": "Emerald"}))
        .await
        .expect("offline edit");
    // A server copy held for the member's review.
    let mut held = remote_of(&world.on_server(ACCOUNT, &acme.public_id).await);
    held.values.insert("custom:tier".into(), json!("Amethyst"));
    world
        .device()
        .hold_conflict(ACCOUNT, &held)
        .await
        .expect("held");
    // A form draft of the record, and a kept one as a record that left
    // leaves behind.
    let key = json!(["edit", ACCOUNT, acme.public_id]).to_string();
    world
        .device()
        .put_local_draft(
            Uuid::now_v7(),
            form_draft(
                &key,
                "edit",
                ACCOUNT,
                json!({
                    "format": 1,
                    "key": {"kind": "edit", "object": ACCOUNT, "record": acme.public_id},
                    "object": ACCOUNT,
                    "record": {"id": acme.public_id, "version": 1, "name": "Acme"},
                    "fields": {
                        "custom:tier": {"start": "Sapphire", "value": "Topaz", "type": "text"},
                        "custom:notes": {"start": "Back door", "value": "Side door", "type": "text"},
                    },
                    "startedAt": 1, "changedAt": 1,
                }),
            ),
        )
        .await
        .expect("draft");
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
    sqlx::query(
        "INSERT INTO replica_drafts (tenant_id, member_id, draft_id, draft_key, kind, object, \
           changed_at_ms, revision, writer, size, document) \
         SELECT tenant_id, member_id, ?1, 'kept-one', 'kept', object, changed_at_ms, 1, \
           'replica', 1, json_object('format', 1, 'fields', json_object(), 'kept', json_object( \
             'reason', 'access_lost', 'values', json_object( \
               'custom:tier', json_object('value', 'Garnet'), \
               'custom:notes', json_object('value', 'Kept note')))) \
         FROM replica_drafts LIMIT 1",
    )
    .bind(Uuid::now_v7().to_string())
    .execute(&pool)
    .await
    .expect("kept draft");
    let gems = ["Sapphire", "Emerald", "Amethyst", "Topaz", "Garnet"];
    for (gem, table) in [
        ("Sapphire", "replica_bases.value"),
        ("Sapphire", "record_history.old_value"),
        ("Emerald", "records.data"),
        ("Emerald", "replica_change_values.change"),
        ("Emerald", "record_history.new_value"),
        ("Emerald", "record_search_terms.term"),
        ("Amethyst", "replica_conflicts.remote"),
        ("Topaz", "replica_drafts.document"),
        ("Garnet", "replica_drafts.document"),
    ] {
        let cells = replica_cells_holding(&world, gem).await;
        assert!(cells.contains(&table.to_owned()), "{gem}: {cells:?}");
    }
    let named = replica_cells_holding(&world, "custom:tier").await;
    assert!(
        named.contains(&"record_changes.fields".to_owned()),
        "{named:?}"
    );

    assert_eq!(
        world.device().held_conflicts().await.expect("held").len(),
        1
    );
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;

    for gem in gems {
        let cells = replica_cells_holding(&world, gem).await;
        assert!(cells.is_empty(), "{gem} is still held in {cells:?}");
    }
    // The member is told by a count alone: their unsent edit and the two
    // drafts that held a value of the field. The conflict, which was over
    // that field only, leaves no card with nothing to choose.
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!(notices.dropped, 3);
    assert!(world
        .device()
        .held_conflicts()
        .await
        .expect("held")
        .is_empty());
    // Acknowledged once shown, and not counted again by a later sync.
    change_field(&world, "custom:notes", json!({"label": "Remarks"})).await;
    world.sync().await;
    let left = world
        .device()
        .acknowledge_local_draft_notices(LocalDraftNotices {
            dropped: 3,
            ..LocalDraftNotices::default()
        })
        .await
        .expect("acknowledged");
    assert_eq!(left, LocalDraftNotices::default());
    assert_eq!(device_field(&world, "custom:tier_copy").await, None);
    // Only the retired definitions still name the field, the formula in
    // its text, with the audit entry and the event of the member's own
    // edit, which hold no value.
    assert_eq!(
        replica_cells_holding(&world, "custom:tier").await,
        [
            "audit_log.metadata",
            "outbox.envelope",
            "field_definitions.api_name",
            "field_definitions.formula"
        ]
    );
    let index_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM record_index WHERE field_id IN \
         (SELECT id FROM field_definitions WHERE api_name = 'custom:tier')",
    )
    .fetch_one(&pool)
    .await
    .expect("index");
    assert_eq!(index_rows, 0);
    // What the member may still read is untouched.
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 2);
    for draft in &drafts {
        let text = draft.document.to_string();
        assert!(text.contains("note") || text.contains("door"), "{text}");
        assert_eq!(
            usize::try_from(draft.size).expect("size"),
            text.len(),
            "the size follows the document"
        );
    }
    assert_eq!(
        world
            .on_device(ACCOUNT, &acme.public_id)
            .await
            .expect("held")
            .values
            .get("custom:notes"),
        Some(&json!("Back door"))
    );
}

/// Nor does the list of what history did not record name such a field, while
/// it goes on naming the others (ADR 0055 §8).
#[tokio::test]
async fn an_unreadable_field_leaves_the_list_of_unrecorded_changes() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire", "custom:notes": "Back door"}),
        )
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:tier": "Emerald", "custom:notes": "Side door"}),
    )
    .await
    .expect("offline edit");
    let list = "record_activity.unrecorded".to_owned();
    for field in ["custom:tier", "custom:notes"] {
        let cells = replica_cells_holding(&world, field).await;
        assert!(cells.contains(&list), "{field}: {cells:?}");
    }
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;
    let cells = replica_cells_holding(&world, "custom:tier").await;
    assert!(!cells.contains(&list), "{cells:?}");
    let cells = replica_cells_holding(&world, "custom:notes").await;
    assert!(cells.contains(&list), "{cells:?}");
}

/// The member's unsent edit to a field goes when the field leaves the
/// device. When the field comes back, nothing of it is pushed: not the
/// value typed, and not a clearing of the server's value.
#[tokio::test]
async fn an_unsent_edit_to_a_field_made_unreadable_is_never_pushed_later() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "Emerald"}))
        .await
        .expect("offline edit");
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;
    change_field(&world, "custom:tier", json!({"read_permission": null})).await;
    world.sync().await;
    world.sync().await;

    let sent = world.client.transport().sent.lock().expect("sent").clone();
    assert!(
        !serde_json::to_string(&sent)
            .expect("sent")
            .contains("custom:tier"),
        "{sent:?}"
    );
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("Sapphire")
    );
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("Sapphire")
    );
    assert!(world
        .device()
        .push_queue()
        .await
        .expect("queue")
        .operations
        .is_empty());
}

/// A device that retired a field before retiring removed its values still
/// holds them. They go with the first definitions it takes under this
/// build, once, also when the field comes back in that same pass: the
/// record then takes the server's value though its version is the one the
/// device holds.
#[tokio::test]
async fn a_returned_field_never_shows_a_value_left_from_before() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;
    world
        .edit(
            &privileged(&world, &[TIER_READ]),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Ruby"}),
        )
        .await;
    world.sync().await;
    // As an older build left it: the retired field's value still in place,
    // and the pass that removes such values not yet run.
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
    let caught_up = || async {
        sqlx::query_scalar::<_, bool>("SELECT retired_fields_scrubbed FROM replica_sync")
            .fetch_one(&pool)
            .await
            .expect("flag")
    };
    assert!(caught_up().await, "the pass ran with the first definitions");
    let older_build = || async {
        let seeded = sqlx::query(
            "UPDATE records SET data = json_set(data, '$.\"custom:tier\"', 'Sapphire') \
             WHERE public_id = ?1",
        )
        .bind(&acme.public_id)
        .execute(&pool)
        .await
        .expect("seed");
        assert_eq!(seeded.rows_affected(), 1);
        sqlx::query("UPDATE replica_sync SET retired_fields_scrubbed = 0")
            .execute(&pool)
            .await
            .expect("flag");
    };
    older_build().await;

    // The next taking of definitions removes it, the field still retired,
    // and that pass does not run again.
    change_field(&world, "custom:notes", json!({"label": "Remarks"})).await;
    world.sync().await;
    assert!(replica_cells_holding(&world, "Sapphire").await.is_empty());
    assert!(caught_up().await);

    // And a field that returns in that same pass starts with none.
    older_build().await;
    change_field(&world, "custom:tier", json!({"read_permission": null})).await;
    world.sync().await;
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("Ruby")
    );
}

// --- Access that changes without a definition (ADR 0024) -----------------

const TIER_WRITE: &str = "accounts.tier.write";

/// The app's side of the loop: what the server's profile route says of the
/// member, and the replica engine the app builds from it. Like the app, it
/// hands the loop an engine only when the member's permissions or roles
/// differ from the one it last handed over.
#[derive(Default)]
struct Profile(std::sync::Mutex<Option<ProfileState>>);

struct ProfileState {
    store: Arc<dyn ObjectStore>,
    device_tenant: Uuid,
    member_id: Uuid,
    permissions: Vec<String>,
    roles: Vec<Uuid>,
    handed: Option<String>,
    reads: usize,
    fails: bool,
    /// Where the app hands the loop an engine.
    handoff: EngineHandoff,
}

impl Profile {
    /// What the profile route answers from now on.
    fn says(&self, world: &World, permissions: &[&str], roles: &[Uuid]) {
        let mut state = self.0.lock().expect("profile");
        let (handed, reads) = state
            .as_ref()
            .map_or((None, 0), |state| (state.handed.clone(), state.reads));
        *state = Some(ProfileState {
            store: world.store.clone(),
            device_tenant: world.device_tenant,
            member_id: world.member_id,
            permissions: permissions
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            roles: roles.to_vec(),
            handed,
            reads,
            fails: false,
            handoff: world.client.handoff(),
        });
    }

    fn fails(&self, fails: bool) {
        if let Some(state) = self.0.lock().expect("profile").as_mut() {
            state.fails = fails;
        }
    }

    /// How many times the loop asked who the member is.
    fn reads(&self) -> usize {
        self.0
            .lock()
            .expect("profile")
            .as_ref()
            .map_or(0, |state| state.reads)
    }
}

#[async_trait]
impl MemberRefresh for Profile {
    async fn refresh(&self) -> Result<(), SyncError> {
        let mut state = self.0.lock().expect("profile");
        let Some(state) = state.as_mut() else {
            return Ok(());
        };
        state.reads += 1;
        if state.fails {
            return Err(SyncError::Transport("the profile was not read".into()));
        }
        let permissions: Vec<&str> = state.permissions.iter().map(String::as_str).collect();
        let engine = ObjectService::new(
            state.store.clone(),
            caller(
                state.device_tenant,
                state.member_id,
                &permissions,
                &state.roles,
            ),
        )
        .with_replica()
        .with_client_ids();
        let version = engine.caller().access_version();
        if state.handed.as_deref() != Some(version.as_str()) {
            state.handed = Some(version);
            state.handoff.set(engine);
        }
        Ok(())
    }
}

/// Waits until the loop's first sync has ended and its stream is open, so
/// what a test changes next reaches the loop while it follows, not in the
/// middle of that sync (where a request for an object just lost is a
/// `404` that ends the loop, for the app to start again).
async fn first_sync_done(world: &World) {
    eventually("the stream opens", || async {
        world.client.transport().streams.load(Ordering::Relaxed) > 0
    })
    .await;
}

/// A world whose loop asks the app who the member is, as the device's does.
async fn world_with_profile(permissions: &[&str]) -> (World, Arc<Profile>) {
    let profile = Arc::new(Profile::default());
    let asked = profile.clone();
    let world = World::build_as(permissions, move |client| client.with_member_refresh(asked)).await;
    profile.says(&world, permissions, &[world.role]);
    (world, profile)
}

/// The member's permissions and roles change on the server, and its
/// profile route says so: no definition and no record moves.
fn member_becomes(world: &World, profile: &Profile, permissions: &[&str], roles: &[Uuid]) {
    world.member_is(permissions, roles);
    profile.says(world, permissions, roles);
}

fn definitions_read(world: &World) -> usize {
    world
        .client
        .transport()
        .definitions_read
        .load(Ordering::Relaxed)
}

/// A role of the member's losing a field's read permission moves no
/// definition. The server's access version for the member differs, so the
/// next sync takes the definitions again: the field is retired and nothing
/// of it stays in the replica's file (ADR 0024 §4), whatever the device's
/// own engine still believes the member holds. An edit to it the member had
/// not sent goes with it, and is counted for the notice (ADR 0036 §5.5).
#[tokio::test]
async fn a_field_lost_through_a_role_leaves_the_replica_at_the_next_sync() {
    let world = World::build_as(&[TIER_READ], |client| client).await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire", "custom:notes": "Back door"}),
        )
        .await;
    world.sync().await;
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("Sapphire")
    );
    device_edit(&world, &acme.public_id, json!({"custom:tier": "Emerald"}))
        .await
        .expect("offline edit");
    let taken = definitions_read(&world);

    world.member_holds(&[]);
    let report = world.sync().await;
    let applied = report
        .definitions
        .expect("the definitions were taken again");
    assert!(
        applied.fields.contains(&format!("{ACCOUNT}.custom:tier")),
        "{applied:?}"
    );
    assert_eq!(definitions_read(&world), taken + 1);
    for gem in ["Sapphire", "Emerald"] {
        let cells = replica_cells_holding(&world, gem).await;
        assert!(cells.is_empty(), "{gem} is still held in {cells:?}");
    }
    assert!(device_field(&world, "custom:tier").await.is_none());
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!(notices.dropped, 1);
    // Nothing of the edit was sent, and the rest of the record stayed.
    let server = privileged(&world, &[TIER_READ])
        .get_record(ACCOUNT, &acme.public_id, true)
        .await
        .expect("server record");
    assert_eq!(tier(&server), Some("Sapphire"));
    assert!(world
        .client
        .transport()
        .sent
        .lock()
        .expect("sent")
        .is_empty());
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:notes"), Some(&json!("Back door")));

    // A later value never arrives, and nothing more is fetched.
    world
        .edit(
            &privileged(&world, &[TIER_READ]),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Ruby"}),
        )
        .await;
    let report = world.sync().await;
    assert!(report.definitions.is_none(), "{report:?}");
    assert_eq!(definitions_read(&world), taken + 1);
    assert!(replica_cells_holding(&world, "Ruby").await.is_empty());
}

/// A role gaining a field's read permission brings the field and its
/// values with the next sync, though no record's version moved.
#[tokio::test]
async fn a_field_gained_through_a_role_arrives_with_its_values() {
    let (world, profile) = world_with_profile(&[]).await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world
        .edit(
            &privileged(&world, &[TIER_READ]),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    assert!(device_field(&world, "custom:tier").await.is_none());
    assert!(replica_cells_holding(&world, "Sapphire").await.is_empty());

    member_becomes(&world, &profile, &[TIER_READ], &[world.role]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(world.device().caller().has(TIER_READ));
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("Sapphire")
    );
}

/// A member taken out of a role loses the objects it alone let them read:
/// the server describes none of them, the device retires them, and the
/// revocation set takes their records off the device (ADR 0024 §4). Put
/// back in the role, the member gets the objects and every record again.
#[tokio::test]
async fn leaving_a_role_takes_its_objects_off_the_device_and_joining_brings_them_back() {
    let (world, profile) = world_with_profile(&[]).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme Holdings", "custom:tier": "Sapphire", "custom:notes": "Back door"}),
        )
        .await;
    let ada = world
        .create(
            &world.member,
            CONTACT,
            json!({"name": "Countess Lovelace", "custom:employer": acme.public_id}),
        )
        .await;
    world.sync().await;
    assert!(world.on_device(ACCOUNT, &acme.public_id).await.is_some());
    assert!(world.on_device(CONTACT, &ada.public_id).await.is_some());
    for held in [
        "Acme Holdings",
        "Sapphire",
        "Back door",
        "Countess Lovelace",
    ] {
        assert!(
            !replica_cells_holding(&world, held).await.is_empty(),
            "{held}"
        );
    }

    member_becomes(&world, &profile, &[], &[]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert_eq!(report.revoked, 2, "{report:?}");
    assert!(world.device().caller().role_ids().is_empty());
    for gone in [
        "Acme Holdings",
        "Sapphire",
        "Back door",
        "Countess Lovelace",
        acme.public_id.as_str(),
        ada.public_id.as_str(),
    ] {
        let cells = replica_cells_holding(&world, gone).await;
        assert!(cells.is_empty(), "{gone} is still held in {cells:?}");
    }
    assert!(world
        .device()
        .list_objects()
        .await
        .expect("objects")
        .is_empty());

    member_becomes(&world, &profile, &[], &[world.role]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert_eq!(world.device().caller().role_ids(), [world.role]);
    let back = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held again");
    assert_eq!(tier(&back), Some("Sapphire"));
    assert!(world.on_device(CONTACT, &ada.public_id).await.is_some());
}

/// A role gaining a field's write permission: the app's engine lets the
/// member change the field once it has reread their profile, and the loop,
/// which acts as the same member from then on, sends the change in the
/// same session. A loop that kept the engine it was opened with would
/// leave the field out of every push.
#[tokio::test]
async fn a_write_permission_gained_through_a_role_is_pushed_in_the_same_session() {
    let (world, profile) = world_with_profile(&[]).await;
    change_field(
        &world,
        "custom:tier",
        json!({"write_permission": TIER_WRITE}),
    )
    .await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:notes": "Back door"}),
        )
        .await;
    world.sync().await;
    assert!(not_writable(
        device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"})).await
    ));

    member_becomes(&world, &profile, &[TIER_WRITE], &[world.role]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(world.device().caller().has(TIER_WRITE));
    // The app's engine after the same profile, as its bridge holds it.
    let bridge = world.device_as(&[TIER_WRITE]);
    world
        .edit(
            &bridge,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    let report = world.sync().await;
    assert!(report.definitions.is_none(), "{report:?}");
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("gold")
    );
}

/// While the member's access stays as it was, no sync, no page and no
/// stream event takes the definitions again or asks who the member is.
#[tokio::test]
async fn access_that_did_not_change_takes_no_definitions() {
    let (world, profile) = world_with_profile(&[]).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    assert_eq!(definitions_read(&world), 1);
    // The first sync asks once who the member is.
    assert_eq!(profile.reads(), 1);

    world
        .edit(
            &world.member,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "gold"}),
        )
        .await;
    world.client.reconnected();
    assert!(world.sync().await.definitions.is_none());
    assert!(world.sync().await.definitions.is_none());
    *world
        .client
        .transport()
        .stream_lifetime
        .lock()
        .expect("lifetime") = std::time::Duration::from_millis(150);
    following(&world, async {
        eventually("the stream opens three times", || async {
            world.client.transport().streams.load(Ordering::Relaxed) >= 3
        })
        .await;
    })
    .await;
    assert_eq!(definitions_read(&world), 1);
    assert_eq!(profile.reads(), 1);
    let taken = world
        .device()
        .definitions_access()
        .await
        .expect("definitions access");
    assert_eq!(
        taken.server,
        Some(world.client.transport().server().caller().access_version())
    );
    assert_eq!(taken.caller, Some(world.device().caller().access_version()));
}

/// A server older than the access version sends none. The device syncs as
/// before: definitions follow the metadata version alone, nothing is asked
/// of the app, and a change to the member's permissions reaches the loop
/// when the app's own profile refresh hands it the engine.
#[tokio::test]
async fn a_server_that_sends_no_access_version_syncs_as_before() {
    let (world, profile) = world_with_profile(&[TIER_READ]).await;
    world
        .client
        .transport()
        .no_access_version
        .store(true, Ordering::Relaxed);
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    assert_eq!(definitions_read(&world), 1);
    assert_eq!(profile.reads(), 0);
    assert_eq!(
        world
            .device()
            .definitions_access()
            .await
            .expect("access")
            .server,
        None
    );

    // A role change the server does not announce.
    member_becomes(&world, &profile, &[], &[world.role]);
    let report = world.sync().await;
    assert!(report.definitions.is_none(), "{report:?}");
    assert!(!replica_cells_holding(&world, "Sapphire").await.is_empty());
    // A definition that moves is still taken.
    change_field(&world, "custom:notes", json!({"label": "Remarks"})).await;
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert_eq!(profile.reads(), 0);
    assert!(replica_cells_holding(&world, "Sapphire").await.is_empty());
    let _ = acme;

    // The app's profile refresh hands the loop the member's engine: the
    // next sync takes it up and the definitions with it.
    member_becomes(&world, &profile, &[TIER_READ], &[world.role]);
    world
        .client
        .handoff()
        .set(world.device_as_roles(&[TIER_READ], &[world.role]));
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(world.device().caller().has(TIER_READ));
    assert!(!replica_cells_holding(&world, "Sapphire").await.is_empty());
    assert!(world.sync().await.definitions.is_none());
}

/// The app hands the loop a new engine while a sync is in flight: the sync
/// finishes as the member it began as, the engine is taken up when it
/// ends, and the next sync takes the definitions as the member they are
/// now. What the earlier sync pushed as the member they were, the server
/// judged as the member they are: an edit to a field they may no longer
/// change is refused there and never stored.
#[tokio::test]
async fn an_engine_handed_over_during_a_sync_is_taken_up_when_it_ends() {
    let world = World::build_as(&[TIER_WRITE], |client| client).await;
    change_field(
        &world,
        "custom:tier",
        json!({"write_permission": TIER_WRITE}),
    )
    .await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "gold"}))
        .await
        .expect("offline edit");

    // The role loses the permission on the server while the device, which
    // has not heard, starts a sync.
    world.member_holds(&[]);
    *world.client.transport().slow.lock().expect("slow") = std::time::Duration::from_millis(150);
    let (report, ()) = tokio::join!(world.sync(), async {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        world.client.handoff().set(world.device_as(&[]));
        // Not taken up while the sync runs.
        assert!(world.device().caller().has(TIER_WRITE));
    });
    *world.client.transport().slow.lock().expect("slow") = std::time::Duration::ZERO;
    // The sync pushed the edit as the member it began as, and the server
    // refused it as the member they are.
    let failed: Vec<&(String, String, String)> = report
        .pushed
        .iter()
        .flat_map(|pushed| pushed.failed.iter())
        .collect();
    assert_eq!(failed.len(), 1, "{report:?}");
    assert_eq!(failed[0].2, "records.field_not_writable", "{report:?}");
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("silver")
    );
    // Taken up once the sync ended, and the next one takes the definitions
    // as that member.
    assert!(!world.device().caller().has(TIER_WRITE));
    // Until the definitions are taken as that member, the member's value
    // is still in the record and its change still in the log, but the
    // engine they now have leaves it out of what it would send.
    let held = |world: &World| {
        let id = acme.public_id.clone();
        let device = world.device();
        async move {
            let record = device.get_record(ACCOUNT, &id, true).await.expect("held");
            tier(&record).map(str::to_owned)
        }
    };
    assert_eq!(held(&world).await.as_deref(), Some("gold"));
    assert!(world.device().push_queue().await.expect("queue").is_empty());
    let sent = world.client.transport().sent.lock().expect("sent").len();
    assert_eq!(sent, 1);
    let taken = definitions_read(&world);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(report.pushed.is_empty(), "{report:?}");
    assert_eq!(definitions_read(&world), taken + 1);
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("silver")
    );
    let report = world.sync().await;
    assert!(report.definitions.is_none(), "{report:?}");
    assert!(report.pushed.is_empty(), "{report:?}");
    assert_eq!(
        world.client.transport().sent.lock().expect("sent").len(),
        sent
    );
    // Taking the definitions as the member they now are handed the edit
    // back (ADR 0024 §3): the device shows the server's value, what the
    // member typed is their draft, and they are told once.
    assert_eq!(held(&world).await.as_deref(), Some("silver"));
    let draft = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(
        draft.document["kept"]["values"]["custom:tier"]["value"],
        "gold"
    );
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!((notices.dropped, notices.kept, notices.returned), (0, 0, 1));
    assert!(world
        .device()
        .held_conflicts()
        .await
        .expect("conflicts")
        .is_empty());
}

/// While the stream is open, a member taken out of a role is announced by
/// a `metadata` event, since the server looks their roles up at every poll:
/// the device takes the definitions and the revocation set at once.
#[tokio::test]
async fn a_role_the_member_leaves_is_announced_on_the_stream() {
    let (world, profile) = world_with_profile(&[]).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Holdings"}))
        .await;
    following(&world, async {
        eventually("the record arrives", || async {
            world.on_device(ACCOUNT, &acme.public_id).await.is_some()
        })
        .await;
        first_sync_done(&world).await;
        member_becomes(&world, &profile, &[], &[]);
        eventually("the object's records leave", || async {
            replica_cells_holding(&world, "Acme Holdings")
                .await
                .is_empty()
        })
        .await;
    })
    .await;
    assert_eq!(world.client.transport().streams.load(Ordering::Relaxed), 1);
    assert!(world.device().caller().role_ids().is_empty());
}

/// A stream keeps the permissions its request began with, so a change to
/// what a role holds is not announced on it. The request that confirms
/// contact while the stream stays open carries the member's access version
/// as it is now, and a sync follows when it differs.
#[tokio::test]
async fn a_permission_a_role_loses_is_found_while_the_stream_stays_open() {
    let profile = Arc::new(Profile::default());
    let asked = profile.clone();
    let world = World::build_as(&[TIER_READ], move |client| {
        client
            .with_member_refresh(asked)
            .with_renew_every(std::time::Duration::from_millis(100))
    })
    .await;
    profile.says(&world, &[TIER_READ], &[world.role]);
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    following(&world, async {
        eventually("the record arrives", || async {
            world.on_device(ACCOUNT, &acme.public_id).await.is_some()
        })
        .await;
        first_sync_done(&world).await;
        member_becomes(&world, &profile, &[], &[world.role]);
        eventually("the field's values leave", || async {
            replica_cells_holding(&world, "Sapphire").await.is_empty()
        })
        .await;
    })
    .await;
    assert!(!world.device().caller().has(TIER_READ));
}

/// The app's own profile refresh hands the loop an engine while the stream
/// is open: the loop syncs at once rather than wait for the stream to end.
#[tokio::test]
async fn an_engine_handed_over_while_following_is_taken_up_at_once() {
    let world = World::build_as(&[TIER_READ], |client| client).await;
    world
        .client
        .transport()
        .no_access_version
        .store(true, Ordering::Relaxed);
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    following(&world, async {
        eventually("the record arrives", || async {
            world.on_device(ACCOUNT, &acme.public_id).await.is_some()
        })
        .await;
        first_sync_done(&world).await;
        world.member_holds(&[]);
        world.client.handoff().set(world.device_as(&[]));
        eventually("the field's values leave", || async {
            replica_cells_holding(&world, "Sapphire").await.is_empty()
        })
        .await;
    })
    .await;
    assert!(!world.device().caller().has(TIER_READ));
}

/// When the app cannot say who the member is, the sync stops before it
/// takes the definitions or pushes anything, and the next one asks again.
#[tokio::test]
async fn a_profile_that_cannot_be_read_stops_the_sync_until_it_can() {
    let (world, profile) = world_with_profile(&[TIER_READ]).await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:notes": "Side door"}),
    )
    .await
    .expect("offline edit");
    let taken = definitions_read(&world);

    member_becomes(&world, &profile, &[], &[world.role]);
    profile.fails(true);
    let stopped = world.client.sync_once(context()).await;
    assert!(
        matches!(stopped, Err(SyncError::Transport(_))),
        "{stopped:?}"
    );
    assert_eq!(definitions_read(&world), taken);
    assert!(world
        .client
        .transport()
        .sent
        .lock()
        .expect("sent")
        .is_empty());

    profile.fails(false);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(replica_cells_holding(&world, "Sapphire").await.is_empty());
    assert_eq!(
        world
            .on_server(ACCOUNT, &acme.public_id)
            .await
            .values
            .get("custom:notes"),
        Some(&json!("Side door"))
    );
}

/// A world following the stream whose loop asks the app who the member
/// is and confirms contact every `renew`.
async fn world_renewing(permissions: &[&str], renew: std::time::Duration) -> (World, Arc<Profile>) {
    let profile = Arc::new(Profile::default());
    let asked = profile.clone();
    let world = World::build_as(permissions, move |client| {
        client.with_member_refresh(asked).with_renew_every(renew)
    })
    .await;
    profile.says(&world, permissions, &[world.role]);
    (world, profile)
}

/// A stream names the member's access with the permissions its request
/// began with, so after a role change that also changed their permissions
/// its label is one no request of its own would give. The device never
/// keeps that label: it asks with a request of its own and keeps that
/// answer. Otherwise, once an administrator took the permission out of the
/// role again, the server's version would equal the stale label the device
/// kept, and the field's values would stay.
#[tokio::test]
async fn a_streams_stale_label_is_never_kept_as_the_access_version() {
    let (world, profile) = world_with_profile(&[]).await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world
        .edit(
            &privileged(&world, &[TIER_READ]),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Sapphire"}),
        )
        .await;
    let joined = Uuid::now_v7();
    following(&world, async {
        eventually("the record arrives", || async {
            world.on_device(ACCOUNT, &acme.public_id).await.is_some()
        })
        .await;
        first_sync_done(&world).await;
        assert!(replica_cells_holding(&world, "Sapphire").await.is_empty());
        // The member joins a role that carries the field's read permission.
        member_becomes(&world, &profile, &[TIER_READ], &[world.role, joined]);
        eventually("the field's values arrive", || async {
            !replica_cells_holding(&world, "Sapphire").await.is_empty()
        })
        .await;
    })
    .await;
    assert_eq!(
        world
            .device()
            .definitions_access()
            .await
            .expect("access")
            .server,
        Some(world.client.transport().server().caller().access_version()),
        "the version kept is the one a request of the device's own is answered with"
    );

    // An administrator takes the permission out of the role: the member's
    // roles are as the stream named them, and their permissions as the
    // stream believed them.
    member_becomes(&world, &profile, &[], &[world.role, joined]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    let cells = replica_cells_holding(&world, "Sapphire").await;
    assert!(cells.is_empty(), "Sapphire is still held in {cells:?}");
    assert!(!world.device().caller().has(TIER_READ));
}

/// A role change that also changes the member's permissions takes the
/// definitions once: the request that confirms contact later finds the
/// version the device kept, not a stream's label to correct.
#[tokio::test]
async fn a_role_change_that_changes_permissions_takes_the_definitions_once() {
    let (world, profile) = world_renewing(&[], std::time::Duration::from_millis(100)).await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world
        .edit(
            &privileged(&world, &[TIER_READ]),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Sapphire"}),
        )
        .await;
    following(&world, async {
        eventually("the record arrives", || async {
            world.on_device(ACCOUNT, &acme.public_id).await.is_some()
        })
        .await;
        first_sync_done(&world).await;
        let taken = definitions_read(&world);
        let asked = profile.reads();
        member_becomes(
            &world,
            &profile,
            &[TIER_READ],
            &[world.role, Uuid::now_v7()],
        );
        eventually("the field's values arrive", || async {
            !replica_cells_holding(&world, "Sapphire").await.is_empty()
        })
        .await;
        // Contact is confirmed several times more.
        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
        assert_eq!(definitions_read(&world), taken + 1);
        assert_eq!(profile.reads(), asked + 1);
    })
    .await;
    assert_eq!(world.client.transport().streams.load(Ordering::Relaxed), 1);
}

/// The revocation set is still owed after a request for it failed: the
/// stream's announcement took the definitions, the request for the set
/// failed and ended the loop, and the next sync asks again, so the records
/// of the object the member lost leave the device.
#[tokio::test]
async fn a_revocation_request_that_fails_on_the_stream_is_made_again() {
    let (world, profile) = world_with_profile(&[]).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Holdings"}))
        .await;
    let stop = tokio::sync::Notify::new();
    let (ended, ()) = tokio::join!(
        world.client.follow(context(), stop.notified(), |_| {}),
        async {
            eventually("the record arrives", || async {
                world.on_device(ACCOUNT, &acme.public_id).await.is_some()
            })
            .await;
            first_sync_done(&world).await;
            world
                .client
                .transport()
                .revocations_fail
                .store(true, Ordering::Relaxed);
            member_becomes(&world, &profile, &[], &[]);
        }
    );
    assert!(
        matches!(ended, Err(SyncError::Server { status: 500, .. })),
        "{ended:?}"
    );
    assert!(!replica_cells_holding(&world, "Acme Holdings")
        .await
        .is_empty());

    world
        .client
        .transport()
        .revocations_fail
        .store(false, Ordering::Relaxed);
    let report = world.sync().await;
    assert_eq!(report.revoked, 1, "{report:?}");
    let cells = replica_cells_holding(&world, "Acme Holdings").await;
    assert!(cells.is_empty(), "the record is still held in {cells:?}");
}

/// The same when the definitions were taken by a sync's pull, because the
/// member's access moved while the sync ran.
#[tokio::test]
async fn a_revocation_request_that_fails_after_the_pull_is_made_again() {
    let (world, profile) = world_with_profile(&[]).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Holdings"}))
        .await;
    world.sync().await;
    assert!(world.on_device(ACCOUNT, &acme.public_id).await.is_some());

    let transport = world.client.transport();
    transport.revocations_fail.store(true, Ordering::Relaxed);
    *transport.slow.lock().expect("slow") = std::time::Duration::from_millis(150);
    // The member leaves the role after the sync's first request was
    // answered and before its pull reads the change log.
    let (stopped, ()) = tokio::join!(world.client.sync_once(context()), async {
        tokio::time::sleep(std::time::Duration::from_millis(220)).await;
        member_becomes(&world, &profile, &[], &[]);
    });
    *transport.slow.lock().expect("slow") = std::time::Duration::ZERO;
    assert!(
        matches!(stopped, Err(SyncError::Server { status: 500, .. })),
        "{stopped:?}"
    );
    assert!(!replica_cells_holding(&world, "Acme Holdings")
        .await
        .is_empty());

    transport.revocations_fail.store(false, Ordering::Relaxed);
    let report = world.sync().await;
    assert_eq!(report.revoked, 1, "{report:?}");
    let cells = replica_cells_holding(&world, "Acme Holdings").await;
    assert!(cells.is_empty(), "the record is still held in {cells:?}");
}

/// A role of the member's loses a field's write permission while an edit
/// to the field waits unsent: no definition moves, and the edit is handed
/// back exactly as for a field made read-only (ADR 0024 §3). The record's
/// other change is still sent. When the permission is theirs again nothing
/// is sent for them: the edit is their draft, to make again if they wish.
#[tokio::test]
async fn an_edit_left_out_for_want_of_a_write_permission_is_handed_back_not_sent_later() {
    let (world, profile) = world_with_profile(&[TIER_WRITE]).await;
    change_field(
        &world,
        "custom:tier",
        json!({"write_permission": TIER_WRITE}),
    )
    .await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "silver"}),
        )
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:tier": "gold", "custom:notes": "Back door"}),
    )
    .await
    .expect("offline edit");

    member_becomes(&world, &profile, &[], &[world.role]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(
        report.pushed.iter().all(|pushed| pushed.failed.is_empty()),
        "{report:?}"
    );
    let sent = world.client.transport().sent.lock().expect("sent").clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(
        !serde_json::to_string(&sent)
            .expect("sent")
            .contains("custom:tier"),
        "{sent:?}"
    );
    let server = world.on_server(ACCOUNT, &acme.public_id).await;
    assert_eq!(tier(&server), Some("silver"));
    assert_eq!(server.values.get("custom:notes"), Some(&json!("Back door")));
    // The device shows the server's value, and the member's is their draft.
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(tier(&held), Some("silver"));
    assert_eq!(held.values.get("custom:notes"), Some(&json!("Back door")));
    let draft = returned_draft(&world, &acme.public_id)
        .await
        .expect("handed back");
    assert_eq!(draft.document["kept"]["reason"], "not_writable");
    let kept = &draft.document["kept"]["values"];
    assert_eq!(kept["custom:tier"]["value"], "gold");
    assert_eq!(kept.as_object().map(Map::len), Some(1), "{kept}");
    assert_eq!(returned_notices(&world).await, 1);

    world.sync().await;
    assert_eq!(returned_notices(&world).await, 1);
    assert_eq!(requests_sent(&world), 1);

    member_becomes(&world, &profile, &[TIER_WRITE], &[world.role]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(report.pushed.is_empty(), "{report:?}");
    assert_eq!(requests_sent(&world), 1);
    assert_eq!(
        tier(&world.on_server(ACCOUNT, &acme.public_id).await),
        Some("silver")
    );
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        Some("silver")
    );
    assert!(world.device().push_queue().await.expect("queue").is_empty());
    assert!(returned_draft(&world, &acme.public_id).await.is_some());
    assert_eq!(returned_notices(&world).await, 1);
    // The member may discard it.
    world
        .device()
        .delete_local_draft(draft.id)
        .await
        .expect("discard");
    assert!(returned_draft(&world, &acme.public_id).await.is_none());
}

/// The edits a member had not sent to a record of an object they then
/// lost are kept as a draft, as for any record that leaves (ADR 0041 §8).
/// While the object is lost the draft is neither listed nor opened: it
/// holds the values they typed and the labels of an object they may no
/// longer read (ADR 0024 §4). It is theirs again when the object is.
/// Its text stays in the replica's file until then, or until it expires
/// (roadmap, G5 follow-ups).
#[tokio::test]
async fn a_kept_draft_of_an_object_the_member_lost_is_not_listed_or_opened() {
    let (world, profile) = world_with_profile(&[]).await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme Holdings"}))
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:notes": "Typed offline"}),
    )
    .await
    .expect("offline edit");
    // A draft the member's own form kept, for the same object.
    let form = Uuid::now_v7();
    world
        .device()
        .put_local_draft(
            form,
            serde_json::from_value(json!({
                "key": "[\"create\",\"custom:account\"]",
                "kind": "create",
                "object": ACCOUNT,
                "expected_revision": 0,
                "writer": "form",
                "document": {"fields": {"name": "Half typed"}},
            }))
            .expect("draft"),
        )
        .await
        .expect("form draft");
    assert_eq!(
        world.device().local_drafts().await.expect("drafts").len(),
        1
    );

    member_becomes(&world, &profile, &[], &[]);
    let report = world.sync().await;
    assert_eq!(report.revoked, 1, "{report:?}");
    let device = world.device();
    assert_eq!(device.local_draft_notices().await.expect("notices").kept, 1);
    let listed = device.local_drafts().await.expect("drafts");
    assert!(listed.is_empty(), "{listed:?}");
    assert!(matches!(
        device.local_draft(form).await,
        Err(ObjectError::NotFound)
    ));
    let held: Vec<String> = sqlx::query_scalar("SELECT draft_id FROM replica_drafts")
        .fetch_all(
            &world
                .databases
                .pool(world.device_tenant)
                .await
                .expect("pool"),
        )
        .await
        .expect("draft ids");
    assert_eq!(held.len(), 2, "the form's draft and the kept one");
    for id in &held {
        let id = Uuid::parse_str(id).expect("id");
        assert!(matches!(
            device.local_draft(id).await,
            Err(ObjectError::NotFound)
        ));
    }
    // Recorded, not fixed here: the text stays in the file meanwhile.
    assert_eq!(
        replica_cells_holding(&world, "Typed offline").await,
        ["replica_drafts.document"]
    );

    member_becomes(&world, &profile, &[], &[world.role]);
    world.sync().await;
    let listed = world.device().local_drafts().await.expect("drafts");
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert!(listed.iter().any(|draft| draft.kind == "kept"
        && draft.document["kept"]["values"]["custom:notes"]["value"] == json!("Typed offline")));
}

/// A record the member made on the device and never sent, of an object
/// they then lost, is not read through the engine: not opened, listed or
/// found by search. What is recorded and not fixed here (roadmap, G5
/// follow-ups): the server never held it, so the revocation set never
/// names it and its values stay in the replica's file under the retired
/// object; and when the object returns the record is on the device again
/// but is not sent until the member changes it.
#[tokio::test]
async fn a_record_never_sent_of_an_object_the_member_lost_is_not_read() {
    let (world, profile) = world_with_profile(&[]).await;
    world.sync().await;
    let local = world
        .create(
            &world.device(),
            ACCOUNT,
            json!({"name": "Local Only Ltd", "custom:notes": "Never sent"}),
        )
        .await;

    member_becomes(&world, &profile, &[], &[]);
    let report = world.sync().await;
    assert!(report.definitions.is_some(), "{report:?}");
    assert!(report.pushed.is_empty(), "{report:?}");
    let device = world.device();
    assert!(matches!(
        device.get_record(ACCOUNT, &local.public_id, true).await,
        Err(ObjectError::NotFound)
    ));
    assert!(device.list_objects().await.expect("objects").is_empty());
    for words in ["Local", "Never"] {
        let found = device
            .search(platform_objects::SearchRequest {
                q: words.into(),
                object: None,
                limit: None,
            })
            .await
            .expect("search");
        assert!(found.is_empty(), "{found:?}");
    }
    assert!(device.local_drafts().await.expect("drafts").is_empty());
    assert!(device.push_queue().await.expect("queue").is_empty());
    // The gap: its values are still in the file.
    assert_eq!(
        replica_cells_holding(&world, "Local Only Ltd").await,
        ["records.name", "records.name_key"]
    );
    assert_eq!(
        replica_cells_holding(&world, "Never sent").await,
        ["records.data"]
    );

    // Back in the role, the member has the record on the device again. It
    // was passed over in the queue while the object was retired, so it is
    // not sent until they change it.
    member_becomes(&world, &profile, &[], &[world.role]);
    let report = world.sync().await;
    assert!(report.pushed.is_empty(), "{report:?}");
    assert!(world.on_device(ACCOUNT, &local.public_id).await.is_some());
    assert!(matches!(
        world
            .member
            .get_record(ACCOUNT, &local.public_id, true)
            .await,
        Err(ObjectError::NotFound)
    ));
    device_edit(
        &world,
        &local.public_id,
        json!({"custom:notes": "Sent after all"}),
    )
    .await
    .expect("edit");
    world.sync().await;
    assert_eq!(
        world
            .on_server(ACCOUNT, &local.public_id)
            .await
            .values
            .get("custom:notes"),
        Some(&json!("Sent after all"))
    );
}

/// A field returns to the device, and the connection drops before the
/// reading of its values begins: the definitions are taken and the object
/// is marked, with no value of the field yet.
async fn tier_returned_but_not_read(world: &World, acme: &Record) {
    change_field(world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;
    world
        .edit(
            &privileged(world, &[TIER_READ]),
            ACCOUNT,
            &acme.public_id,
            json!({"custom:tier": "Ruby"}),
        )
        .await;
    world.sync().await;
    change_field(world, "custom:tier", json!({"read_permission": null})).await;
    *world.client.transport().records_left.lock().expect("pages") = Some(0);
    world
        .client
        .sync_once(context())
        .await
        .expect_err("the reading is cut off");
    *world.client.transport().records_left.lock().expect("pages") = None;
    assert_eq!(
        world.device().pending_record_loads().await.expect("marks"),
        [ACCOUNT]
    );
    assert_eq!(
        tier(
            &world
                .on_device(ACCOUNT, &acme.public_id)
                .await
                .expect("held")
        ),
        None
    );
}

/// The full reading an added field asks for comes after the push: one that
/// is cut off, at this sync and the next, still sends the member's unsent
/// edit, and the push never empties the field that arrived.
#[tokio::test]
async fn a_reading_cut_off_still_pushes_the_members_unsent_edit() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    world.sync().await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:notes": "call back"}),
    )
    .await
    .expect("offline edit");
    // An administrator adds a field and fills it: every device reads the
    // object again.
    world
        .admin
        .create_field(ACCOUNT, field("grade", FieldType::Text), context())
        .await
        .expect("grade");
    world
        .edit(
            &world.admin,
            ACCOUNT,
            &acme.public_id,
            json!({"custom:grade": "A"}),
        )
        .await;

    for _ in 0..2 {
        *world.client.transport().records_left.lock().expect("pages") = Some(0);
        world
            .client
            .sync_once(context())
            .await
            .expect_err("the reading is cut off");
        let server = world.on_server(ACCOUNT, &acme.public_id).await;
        assert_eq!(
            server.values.get("custom:notes"),
            Some(&json!("call back")),
            "the edit was pushed before the reading"
        );
        assert_eq!(server.values.get("custom:grade"), Some(&json!("A")));
        assert!(world
            .device()
            .push_queue()
            .await
            .expect("queue")
            .operations
            .is_empty());
    }
    *world.client.transport().records_left.lock().expect("pages") = None;
    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:grade"), Some(&json!("A")));
    assert_eq!(held.values.get("custom:notes"), Some(&json!("call back")));
    assert!(world
        .device()
        .pending_record_loads()
        .await
        .expect("marks")
        .is_empty());
}

/// A field the member emptied and has not sent has no value on the device
/// either, but it is their edit, not a field that arrived: the server's
/// copy at the version the device holds changes nothing, and the clearing
/// is not made a second time.
#[tokio::test]
async fn an_unsent_clearing_is_not_taken_for_a_field_that_arrived() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": null}))
        .await
        .expect("offline clearing");
    let queued = world.device().push_queue().await.expect("queue").operations;
    let remote = remote_of(&world.on_server(ACCOUNT, &acme.public_id).await);

    let applied = world
        .device()
        .apply_remote(ACCOUNT, &remote, None)
        .await
        .expect("applied");
    assert!(matches!(applied, Applied::Unchanged(_)), "{applied:?}");
    assert_eq!(
        world.device().push_queue().await.expect("queue").operations,
        queued
    );

    world.sync().await;
    assert_eq!(tier(&world.on_server(ACCOUNT, &acme.public_id).await), None);
}

/// A field arrives at the version the device holds while the member has an
/// unsent edit to another field: the copy merges, the value arrives and
/// the edit is kept and sent.
#[tokio::test]
async fn a_field_arrives_beside_an_unsent_edit_to_another_field() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    tier_returned_but_not_read(&world, &acme).await;
    device_edit(
        &world,
        &acme.public_id,
        json!({"custom:notes": "call back"}),
    )
    .await
    .expect("offline edit");
    let remote = remote_of(&world.on_server(ACCOUNT, &acme.public_id).await);

    let applied = world
        .device()
        .apply_remote(ACCOUNT, &remote, None)
        .await
        .expect("applied");
    assert!(matches!(applied, Applied::Conflict(_)), "{applied:?}");
    let merge = world
        .device()
        .merge_remote(ACCOUNT, &remote)
        .await
        .expect("merge");
    assert!(merge.is_automatic(), "{merge:?}");
    world
        .device()
        .settle(ACCOUNT, &remote, &Choices::default(), context())
        .await
        .expect("settled");
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(tier(&held), Some("Ruby"));
    assert_eq!(held.values.get("custom:notes"), Some(&json!("call back")));
    // Taken once: the same copy again changes nothing.
    let again = world
        .device()
        .apply_remote(ACCOUNT, &remote, None)
        .await
        .expect("applied");
    assert!(matches!(again, Applied::Unchanged(_)), "{again:?}");

    world.sync().await;
    let server = world.on_server(ACCOUNT, &acme.public_id).await;
    assert_eq!(tier(&server), Some("Ruby"));
    assert_eq!(server.values.get("custom:notes"), Some(&json!("call back")));
}

/// A field arrives at the version the device holds for a record the member
/// deleted and has not sent: the deletion stays, and is sent.
#[tokio::test]
async fn a_field_arrives_for_a_record_with_an_unsent_deletion() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    tier_returned_but_not_read(&world, &acme).await;
    let current = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    world
        .device()
        .delete_record(ACCOUNT, &acme.public_id, current.version, context())
        .await
        .expect("deleted");
    let remote = remote_of(&world.on_server(ACCOUNT, &acme.public_id).await);

    let applied = world
        .device()
        .apply_remote(ACCOUNT, &remote, None)
        .await
        .expect("applied");
    if matches!(applied, Applied::Conflict(_)) {
        let merge = world
            .device()
            .merge_remote(ACCOUNT, &remote)
            .await
            .expect("merge");
        assert!(merge.is_automatic(), "{merge:?}");
        world
            .device()
            .settle(ACCOUNT, &remote, &Choices::default(), context())
            .await
            .expect("settled");
    }
    let held = world
        .device()
        .get_record(ACCOUNT, &acme.public_id, true)
        .await
        .expect("held");
    assert!(held.deleted_at.is_some(), "the deletion stays");

    world.sync().await;
    let server = world
        .admin
        .get_record(ACCOUNT, &acme.public_id, true)
        .await
        .expect("server");
    assert!(server.deleted_at.is_some(), "the deletion was sent");
    assert!(world
        .device()
        .push_queue()
        .await
        .expect("queue")
        .operations
        .is_empty());
}

/// The member writes a returned field before the server's value of it has
/// arrived. When the reading meets that edit unsent, both values stand and
/// the member chooses: the server's is not silently replaced, nor theirs.
#[tokio::test]
async fn a_value_written_before_the_returned_fields_value_arrived_is_held() {
    let world = World::new().await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    world.sync().await;
    tier_returned_but_not_read(&world, &acme).await;
    device_edit(&world, &acme.public_id, json!({"custom:tier": "Emerald"}))
        .await
        .expect("offline edit");
    let remote = remote_of(&world.on_server(ACCOUNT, &acme.public_id).await);

    let applied = world
        .device()
        .apply_remote(ACCOUNT, &remote, None)
        .await
        .expect("applied");
    assert!(matches!(applied, Applied::Conflict(_)), "{applied:?}");
    let merge = world
        .device()
        .merge_remote(ACCOUNT, &remote)
        .await
        .expect("merge");
    assert_eq!(merge.conflicts.len(), 1, "{merge:?}");
    assert_eq!(merge.conflicts[0].field, "custom:tier");
    assert_eq!(merge.conflicts[0].base, Value::Null);
    assert_eq!(merge.conflicts[0].local, json!("Emerald"));
    assert_eq!(merge.conflicts[0].server, json!("Ruby"));
    // The same value on both sides is no conflict.
    device_edit(&world, &acme.public_id, json!({"custom:tier": "Ruby"}))
        .await
        .expect("offline edit");
    let same = world
        .device()
        .apply_remote(ACCOUNT, &remote, None)
        .await
        .expect("applied");
    assert!(matches!(same, Applied::Unchanged(_)), "{same:?}");
}

/// A roll-up the member may read again brings its values, which are the
/// server's: the device holds none until the object is read again.
#[tokio::test]
async fn a_roll_up_made_readable_brings_its_values() {
    let world = World::new().await;
    world
        .admin
        .create_object(
            CreateObject {
                name: "line".into(),
                label: "Line".into(),
                plural_label: "Lines".into(),
                description: None,
                name_label: None,
                sharing_model: None,
                grant_hierarchy: None,
                track_history: None,
                searchable: None,
                in_navigation: None,
                notes_enabled: None,
            },
            context(),
        )
        .await
        .expect("line");
    world
        .admin
        .set_object_permission(
            "custom:line",
            world.role,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant");
    let mut parent = field("account", FieldType::MasterDetail);
    parent.reference_object = Some(ACCOUNT.into());
    world
        .admin
        .create_field("custom:line", parent, context())
        .await
        .expect("master-detail");
    let mut lines = field("lines", FieldType::Rollup);
    lines.rollup = Some(CreateRollup {
        function: RollupFunction::Count,
        object: "custom:line".into(),
        relationship: "custom:account".into(),
        field: None,
    });
    lines.read_permission = Some(TIER_READ.into());
    world
        .admin
        .create_field(ACCOUNT, lines, context())
        .await
        .expect("roll-up");
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    for name in ["One", "Two"] {
        world
            .create(
                &world.admin,
                "custom:line",
                json!({"name": name, "custom:account": acme.public_id}),
            )
            .await;
    }
    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:lines"), None);

    change_field(&world, "custom:lines", json!({"read_permission": null})).await;
    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:lines"), Some(&json!(2)));
    assert!(world
        .device()
        .pending_record_loads()
        .await
        .expect("marks")
        .is_empty());
}

/// A roll-up the device computed over a value since handed back follows
/// the value back: the master shows the server's sum again.
#[tokio::test]
async fn a_roll_up_over_a_value_handed_back_is_computed_again() {
    let world = World::new().await;
    world
        .admin
        .create_object(
            CreateObject {
                name: "line".into(),
                label: "Line".into(),
                plural_label: "Lines".into(),
                description: None,
                name_label: None,
                sharing_model: None,
                grant_hierarchy: None,
                track_history: None,
                searchable: None,
                in_navigation: None,
                notes_enabled: None,
            },
            context(),
        )
        .await
        .expect("line");
    world
        .admin
        .set_object_permission(
            "custom:line",
            world.role,
            AccessFlags {
                read: true,
                create: true,
                edit: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant");
    let mut parent = field("account", FieldType::MasterDetail);
    parent.reference_object = Some(ACCOUNT.into());
    world
        .admin
        .create_field("custom:line", parent, context())
        .await
        .expect("master-detail");
    world
        .admin
        .create_field("custom:line", field("amount", FieldType::Number), context())
        .await
        .expect("amount");
    let mut total = field("total", FieldType::Rollup);
    total.rollup = Some(CreateRollup {
        function: RollupFunction::Sum,
        object: "custom:line".into(),
        relationship: "custom:account".into(),
        field: Some("custom:amount".into()),
    });
    world
        .admin
        .create_field(ACCOUNT, total, context())
        .await
        .expect("roll-up");
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let line = world
        .create(
            &world.member,
            "custom:line",
            json!({"name": "One", "custom:account": acme.public_id, "custom:amount": 10}),
        )
        .await;
    world.sync().await;
    let total_on_device = || async {
        world
            .on_device(ACCOUNT, &acme.public_id)
            .await
            .expect("held")
            .values
            .get("custom:total")
            .and_then(Value::as_f64)
    };
    assert_eq!(total_on_device().await, Some(10.0));
    let current = world
        .device()
        .get_record("custom:line", &line.public_id, true)
        .await
        .expect("line");
    world
        .device()
        .update_record(
            "custom:line",
            &line.public_id,
            current.version,
            &body(json!({"custom:amount": 25})),
            context(),
        )
        .await
        .expect("offline edit");
    assert_eq!(total_on_device().await, Some(25.0));
    let (object, _) = world.admin.describe("custom:line").await.expect("describe");
    let version = object.field("custom:amount").expect("field").version;
    world
        .admin
        .update_field(
            "custom:line",
            "custom:amount",
            serde_json::from_value(json!({"read_only": true, "expected_version": version}))
                .expect("change"),
            context(),
        )
        .await
        .expect("read-only");

    world.sync().await;
    let held = world
        .device()
        .get_record("custom:line", &line.public_id, true)
        .await
        .expect("line");
    assert_eq!(
        held.values.get("custom:amount").and_then(Value::as_f64),
        Some(10.0)
    );
    assert_eq!(total_on_device().await, Some(10.0));
    assert_eq!(returned_notices(&world).await, 1);
}

/// A field that leaves takes nothing of a field with the same name in
/// another object: its values, the member's unsent edit to it and their
/// draft stay, and the edit is sent.
#[tokio::test]
async fn a_field_that_leaves_takes_nothing_of_its_namesake_in_another_object() {
    let world = World::new().await;
    world
        .admin
        .create_field(CONTACT, field("tier", FieldType::Text), context())
        .await
        .expect("namesake");
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire"}),
        )
        .await;
    let ada = world
        .create(
            &world.member,
            CONTACT,
            json!({"name": "Ada", "custom:tier": "Opal"}),
        )
        .await;
    world.sync().await;
    world
        .device()
        .update_record(
            CONTACT,
            &ada.public_id,
            ada.version,
            &body(json!({"custom:tier": "Pearl"})),
            context(),
        )
        .await
        .expect("offline edit");
    let key = json!(["edit", CONTACT, ada.public_id]).to_string();
    world
        .device()
        .put_local_draft(
            Uuid::now_v7(),
            form_draft(
                &key,
                "edit",
                CONTACT,
                json!({
                    "format": 1,
                    "key": {"kind": "edit", "object": CONTACT, "record": ada.public_id},
                    "object": CONTACT,
                    "record": {"id": ada.public_id, "version": 1, "name": "Ada"},
                    "fields": {
                        "custom:tier": {"start": "Opal", "value": "Jade", "type": "text"},
                    },
                    "startedAt": 1, "changedAt": 1,
                }),
            ),
        )
        .await
        .expect("draft");

    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;

    assert_eq!(device_field(&world, "custom:tier").await, None);
    assert!(replica_cells_holding(&world, "Sapphire").await.is_empty());
    let held = world
        .on_device(CONTACT, &ada.public_id)
        .await
        .expect("held");
    assert_eq!(held.values.get("custom:tier"), Some(&json!("Pearl")));
    assert_eq!(
        world
            .on_server(CONTACT, &ada.public_id)
            .await
            .values
            .get("custom:tier"),
        Some(&json!("Pearl")),
        "the edit to the namesake was sent"
    );
    let drafts = world.device().local_drafts().await.expect("drafts");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].revision, 1, "the draft was not touched");
    assert_eq!(
        drafts[0].document["fields"]["custom:tier"]["value"],
        json!("Jade")
    );
    assert_eq!(
        drafts[0].document["fields"]["custom:tier"]["start"],
        json!("Opal")
    );
    let notices = world.device().local_draft_notices().await.expect("notices");
    assert_eq!(notices.dropped, 0);
    assert!(world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held")
        .values
        .is_empty());
}

/// What a lookup held before the record it named was deleted goes with
/// the lookup when it leaves the device.
#[tokio::test]
async fn a_lookup_that_leaves_takes_what_it_held_before_a_deletion() {
    let world = World::new().await;
    let acme = world
        .create(&world.member, ACCOUNT, json!({"name": "Acme"}))
        .await;
    let ada = world
        .create(
            &world.member,
            CONTACT,
            json!({"name": "Ada", "custom:employer": acme.public_id}),
        )
        .await;
    world.sync().await;
    let pool = world
        .databases
        .pool(world.device_tenant)
        .await
        .expect("pool");
    // As the device records a lookup it cleared when Acme was deleted.
    let seeded = sqlx::query(
        "INSERT INTO record_cleared_lookups (tenant_id, deleted_record_id, record_id, field_id, \
           value, cleared_version, changed, cleared_at) \
         SELECT c.tenant_id, a.id, c.id, f.id, json_quote(?1), 1, 0, '2026-01-01T00:00:00Z' \
         FROM records AS c, records AS a, field_definitions AS f \
         WHERE c.public_id = ?2 AND a.public_id = ?1 AND f.api_name = 'custom:employer'",
    )
    .bind(&acme.public_id)
    .bind(&ada.public_id)
    .execute(&pool)
    .await
    .expect("seed");
    assert_eq!(seeded.rows_affected(), 1);

    let (object, _) = world.admin.describe(CONTACT).await.expect("describe");
    let version = object.field("custom:employer").expect("field").version;
    world
        .admin
        .update_field(
            CONTACT,
            "custom:employer",
            serde_json::from_value(json!({
                "read_permission": TIER_READ,
                "expected_version": version,
            }))
            .expect("change"),
            context(),
        )
        .await
        .expect("field changed");
    world.sync().await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM record_cleared_lookups")
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(left, 0);
}

/// Notes turned back on and a field made readable again before the same
/// sync: a record with notes takes both from the one copy the server
/// sends at the version the device holds.
#[tokio::test]
async fn notes_turned_on_and_a_field_returned_arrive_together() {
    let world = World::new().await;
    set_notes(&world, true).await;
    let acme = world
        .create(
            &world.member,
            ACCOUNT,
            json!({"name": "Acme", "custom:tier": "Sapphire", "notes": "Ring twice"}),
        )
        .await;
    world.sync().await;
    set_notes(&world, false).await;
    change_field(&world, "custom:tier", json!({"read_permission": TIER_READ})).await;
    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!((held.notes.as_deref(), tier(&held)), (None, None));

    set_notes(&world, true).await;
    change_field(&world, "custom:tier", json!({"read_permission": null})).await;
    world.sync().await;
    let held = world
        .on_device(ACCOUNT, &acme.public_id)
        .await
        .expect("held");
    assert_eq!(
        (held.notes.as_deref(), tier(&held)),
        (Some("Ring twice"), Some("Sapphire"))
    );
    assert!(world
        .device()
        .pending_record_loads()
        .await
        .expect("marks")
        .is_empty());
}

/// A lookup to a record the device does not hold is remembered by that
/// record's id until it arrives. That goes with the lookup when it leaves.
#[tokio::test]
async fn a_lookup_that_leaves_takes_the_id_it_waited_for() {
    let world = World::new().await;
    // An account the member cannot read, and their contact pointing at it.
    let hidden = world
        .create(&world.admin, ACCOUNT, json!({"name": "Office only"}))
        .await;
    let ada = world
        .create(&world.member, CONTACT, json!({"name": "Ada"}))
        .await;
    world
        .edit(
            &world.admin,
            CONTACT,
            &ada.public_id,
            json!({"custom:employer": hidden.public_id}),
        )
        .await;
    world.sync().await;
    assert!(world.on_device(ACCOUNT, &hidden.public_id).await.is_none());
    let cells = replica_cells_holding(&world, &hidden.public_id).await;
    assert!(
        cells.contains(&"replica_pending_references.target_public_id".to_owned()),
        "{cells:?}"
    );

    let (object, _) = world.admin.describe(CONTACT).await.expect("describe");
    let version = object.field("custom:employer").expect("field").version;
    world
        .admin
        .update_field(
            CONTACT,
            "custom:employer",
            serde_json::from_value(json!({
                "read_permission": TIER_READ,
                "expected_version": version,
            }))
            .expect("change"),
            context(),
        )
        .await
        .expect("field changed");
    world.sync().await;
    let cells = replica_cells_holding(&world, &hidden.public_id).await;
    assert!(cells.is_empty(), "still held in {cells:?}");
}
