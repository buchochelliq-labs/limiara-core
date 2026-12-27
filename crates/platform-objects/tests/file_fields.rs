//! The two field types that hold files, `photos` and `signature` (ADR 0055,
//! slice 2), through the engine on SQLite, the only store that keeps files.

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use platform_objects::file_fields::{
    SHOWN_VERSION_INVALID, SIGNATURE_CHANGED, SIGNATURE_NOT_RESTORED, TOO_MANY_FILES,
};
use platform_objects::record_files::{RecordFiles, RefusedImage, Unsaved, REFUSED_FILES_MAX};
use platform_objects::service::{ListRecords, FILE_FIELDS_UNAVAILABLE};
use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::*;
use platform_storage::files::FileVariant;
use platform_storage::sqlite::SqliteTenantDatabases;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const NOTE: &str = "custom:note";
const PHOTOS: &str = "custom:pictures";
const SIGNATURE: &str = "custom:mark";

struct TestClock(Mutex<DateTime<Utc>>);

impl WallClock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().expect("clock")
    }
}

struct World {
    _directory: tempfile::TempDir,
    databases: Arc<SqliteTenantDatabases>,
    store: Arc<dyn ObjectStore>,
    files: RecordFiles,
    tenant: Uuid,
    clock: Arc<TestClock>,
    owner: ObjectService,
}

fn day(day: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 1, 9, 0, 0).unwrap() + TimeDelta::days(day)
}

fn jpeg(content: &str) -> Vec<u8> {
    [&[0xFF, 0xD8, 0xFF][..], content.as_bytes()].concat()
}

fn png(content: &str) -> Vec<u8> {
    [&b"\x89PNG\r\n\x1a\n"[..], content.as_bytes()].concat()
}

/// The ids in a list of references.
fn ids(value: Option<&Value>) -> Vec<Uuid> {
    let list = match value {
        Some(Value::Array(list)) => list.clone(),
        Some(one) => vec![one.clone()],
        None => Vec::new(),
    };
    list.iter().map(|one| from(one["id"].clone())).collect()
}

fn context() -> MutationContext {
    MutationContext::new(Uuid::now_v7())
}

fn body(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("a definition")
}

fn codes(error: &ObjectError) -> Vec<&'static str> {
    match error {
        ObjectError::Validation(issues) | ObjectError::Refused(_, issues) => {
            issues.iter().map(|issue| issue.code).collect()
        }
        ObjectError::Conflict(code) => vec![code],
        other => panic!("no codes: {other:?}"),
    }
}

impl World {
    /// A workspace whose notes keep history and hold photos and a signature.
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let databases = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(databases.clone()));
        let tenant = Uuid::now_v7();
        let clock = Arc::new(TestClock(Mutex::new(day(0))));
        let owner = ObjectService::new(
            store.clone(),
            ObjectCaller::new(
                tenant,
                Uuid::now_v7(),
                [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                    .map(str::to_owned)
                    .into(),
                Vec::new(),
            )
            .in_person(),
        )
        .with_own_recycle_bin(clock.clone())
        .with_file_fields();
        let world = Self {
            _directory: directory,
            files: RecordFiles::new(store.clone(), Arc::new(databases.files().clone()), tenant),
            databases,
            store,
            tenant,
            clock,
            owner,
        };
        world
            .owner
            .create_object(
                from(json!({
                    "name": "note", "label": "Note", "plural_label": "Notes",
                    "track_history": true,
                })),
                context(),
            )
            .await
            .expect("object");
        for field in [
            json!({"name": "pictures", "label": "Pictures", "field_type": "photos",
                "track_history": true}),
            json!({"name": "mark", "label": "Mark", "field_type": "signature"}),
            json!({"name": "text", "label": "Text", "field_type": "text",
                "track_history": true}),
        ] {
            world.field(field).await.expect("field");
        }
        world
    }

    async fn field(&self, field: Value) -> Result<FieldDefinition, ObjectError> {
        self.owner.create_field(NOTE, from(field), context()).await
    }

    fn at(&self, time: DateTime<Utc>) {
        *self.clock.0.lock().expect("clock") = time;
    }

    /// Another member of the workspace, who holds `permissions`.
    fn member(&self, permissions: &[&str]) -> ObjectService {
        ObjectService::new(
            self.store.clone(),
            ObjectCaller::new(
                self.tenant,
                Uuid::now_v7(),
                permissions.iter().map(|one| (*one).to_owned()).collect(),
                Vec::new(),
            ),
        )
        .with_own_recycle_bin(self.clock.clone())
    }

    async fn read(&self, record: &Record) -> Record {
        self.owner
            .get_record(NOTE, &record.public_id, true)
            .await
            .expect("record")
    }

    async fn update(&self, record: &Record, change: Value) -> Result<Record, ObjectError> {
        let version = self.read(record).await.version;
        self.owner
            .update_record(NOTE, &record.public_id, version, &body(change), context())
            .await
    }

    async fn prepared_photo(&self, record: &Record, content: &str) -> FileSave {
        let target = self
            .owner
            .file_target(NOTE, &record.public_id, PHOTOS)
            .await
            .expect("target");
        self.owner
            .new_file(
                &self.files,
                target,
                CleanImage::photo(jpeg(content), jpeg("small"), (4, 3)).expect("photo"),
                FileDetails::Photo {
                    source: PhotoSource::Camera,
                    caption: Some(format!("Of {content}")),
                },
                context(),
            )
            .expect("prepared")
    }

    async fn photo(&self, record: &Record, content: &str) -> Uuid {
        let mut save = self.prepared_photo(record, content).await;
        save.save(&self.files).await.expect("saved").id
    }

    async fn prepared_signature(
        &self,
        record: &Record,
        signer: &str,
        replaces: Option<Uuid>,
    ) -> FileSave {
        let target = self
            .owner
            .file_target(NOTE, &record.public_id, SIGNATURE)
            .await
            .expect("target");
        self.owner
            .new_file(
                &self.files,
                target,
                CleanImage::signature(png(signer), (4, 3)).expect("signature"),
                FileDetails::Signature {
                    signer: signer.to_owned(),
                    replaces,
                },
                context(),
            )
            .expect("prepared")
    }

    async fn sign(&self, record: &Record, signer: &str, replaces: Option<Uuid>) -> Uuid {
        let mut save = self.prepared_signature(record, signer, replaces).await;
        save.save(&self.files).await.expect("saved").id
    }

    async fn history(&self, record: &Record) -> Vec<HistoryEntry> {
        self.owner
            .record_history(NOTE, &record.public_id, None, Some(200))
            .await
            .expect("history")
            .0
            .entries
    }

    async fn changed(&self, record: &Record) -> Vec<String> {
        self.owner
            .changed_after_signing(NOTE, &record.public_id, SIGNATURE)
            .await
            .expect("changes")
            .fields
    }

    async fn removed(&self, record: &Record, field: &str) -> Vec<RemovedFile> {
        self.owner
            .removed_files(NOTE, &record.public_id, field)
            .await
            .expect("removed files")
    }

    /// Every text a table holds of the workspace, its rows as JSON.
    async fn rows(&self, table: &str, columns: &str) -> Vec<String> {
        let pool = self.databases.pool(self.tenant).await.expect("pool");
        sqlx::query_scalar(&format!("SELECT {columns} FROM {table}"))
            .fetch_all(&pool)
            .await
            .expect("rows")
    }

    /// Files on disk, of any kind.
    fn on_disk(&self) -> usize {
        std::fs::read_dir(self.databases.files().folder_for(self.tenant))
            .map_or(0, |entries| entries.count())
    }

    async fn note(&self) -> Record {
        self.owner
            .create_record(NOTE, &body(json!({"name": "A note"})), context())
            .await
            .expect("record")
    }
}

#[tokio::test]
async fn an_engine_as_released_creates_no_field_that_holds_files() {
    let world = World::new().await;
    // As every app makes it.
    let released = ObjectService::new(world.store.clone(), world.owner.caller().clone());
    // And in a copy of a server's workspace, whose files have nowhere to go.
    let replica = world.owner.clone().with_replica();
    for engine in [&released, &replica] {
        for kind in ["photos", "signature"] {
            let refused = engine
                .create_field(
                    NOTE,
                    from(json!({"name": "more", "label": "More", "field_type": kind})),
                    context(),
                )
                .await
                .expect_err("refused");
            assert_eq!(codes(&refused), [FILE_FIELDS_UNAVAILABLE], "{kind}");
        }
    }
    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    assert!(object.field("custom:more").is_none());
}

/// The feature that lets an engine create such a field is for tests, and for
/// development builds of the app shell, which name it one by one: it is in no
/// default, no dependency turns it on, and a release build with it does not
/// compile.
#[test]
fn no_app_turns_file_fields_on() {
    fn manifests(directory: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(directory).expect("directory") {
            let path = entry.expect("entry").path();
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if path.is_dir() && !matches!(&*name, "target" | "node_modules" | "gen") {
                manifests(&path, found);
            } else if name == "Cargo.toml" {
                found.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = vec![root.join("Cargo.toml")];
    for directory in ["crates", "plugins", "apps"] {
        manifests(&root.join(directory), &mut found);
    }
    assert!(found.len() > 20, "the manifests are where they were");
    let mut named = 0;
    for path in found {
        let mut section = String::new();
        for line in std::fs::read_to_string(&path).expect("manifest").lines() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if line.starts_with('[') {
                section = line.to_owned();
            } else if line.contains("file-fields") {
                named += 1;
                let feature = [
                    ("platform-objects", "file-fields = []"),
                    (
                        "platform-device",
                        "file-fields = [\"platform-objects/file-fields\"]",
                    ),
                    (
                        "src-tauri",
                        "development-file-fields = [\"platform-device/file-fields\"]",
                    ),
                ];
                let of = path.parent().and_then(Path::file_name);
                assert!(
                    section == "[dev-dependencies]"
                        || (section == "[features]"
                            && feature.iter().any(|(owner, declared)| {
                                of == Some(owner.as_ref()) && line == *declared
                            })),
                    "{}: {section} {line}",
                    path.display()
                );
            }
        }
    }
    assert!(named >= 2, "the feature is still called that");
    let device = std::fs::read_to_string(root.join("crates/platform-device/src/lib.rs"))
        .expect("the device crate");
    assert!(
        device.contains(
            "#[cfg(all(feature = \"file-fields\", not(debug_assertions)))]\ncompile_error!("
        ),
        "a release build with the feature does not compile"
    );
    let release = std::fs::read_to_string(root.join(".github/workflows/testflight.yml"))
        .expect("the release workflow");
    for word in ["file-fields", "--features", "--mode", "build:development"] {
        assert!(!release.contains(word), "a release names no such build");
    }
}

#[tokio::test]
async fn a_field_that_holds_files_takes_no_setting_it_cannot_keep() {
    let world = World::new().await;
    let made = |settings: Value| {
        let world = &world;
        async move {
            let mut field = json!({"name": "more", "label": "More"});
            field
                .as_object_mut()
                .expect("object")
                .extend(body(settings));
            world.field(field).await
        }
    };
    for kind in ["photos", "signature"] {
        for (setting, value) in [
            ("required", json!(true)),
            ("indexed", json!(true)),
            ("searchable", json!(true)),
            ("default_value", json!([])),
        ] {
            let refused = made(json!({"field_type": kind, setting: value}))
                .await
                .expect_err("refused");
            assert_eq!(
                codes(&refused),
                ["objects.file_field_settings_invalid"],
                "{kind} {setting}"
            );
        }
        let refused = made(json!({"field_type": kind, "unique": true}))
            .await
            .expect_err("refused");
        assert!(codes(&refused).contains(&"objects.unique_not_allowed"));
    }
    for (kind, max, code) in [
        ("photos", 0, "objects.max_length_invalid"),
        ("photos", 51, "objects.max_length_invalid"),
        ("signature", 1, "objects.max_length_not_allowed"),
    ] {
        let refused = made(json!({"field_type": kind, "max_length": max}))
            .await
            .expect_err("refused");
        assert_eq!(codes(&refused), [code]);
    }
    let most = made(json!({"field_type": "photos", "max_length": 50}))
        .await
        .expect("50 photos");
    assert_eq!(most.max_length, Some(50));

    // A signature's history cannot be turned off, nor either made required.
    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let mark = object.field(SIGNATURE).expect("signature");
    assert!(mark.track_history, "though nobody asked for it");
    for (name, change, code) in [
        (
            SIGNATURE,
            json!({"track_history": false}),
            "objects.signature_history_required",
        ),
        (
            SIGNATURE,
            json!({"required": true}),
            "objects.file_field_settings_invalid",
        ),
        (
            PHOTOS,
            json!({"indexed": true}),
            "objects.file_field_settings_invalid",
        ),
        (
            PHOTOS,
            json!({"default_value": []}),
            "objects.file_field_settings_invalid",
        ),
    ] {
        let mut change = body(change);
        change.insert("expected_version".into(), json!(1));
        let refused = world
            .owner
            .update_field(NOTE, name, from(Value::Object(change)), context())
            .await
            .expect_err("refused");
        assert_eq!(codes(&refused), [code], "{name}");
    }
}

#[tokio::test]
async fn formulas_only_ask_whether_files_are_there_or_changed() {
    let world = World::new().await;
    let rule = |name: String, condition: &str| {
        world.owner.create_validation_rule(
            NOTE,
            from(json!({"name": name, "condition": condition, "message": "No"})),
            context(),
        )
    };
    for (n, condition) in [
        "ISBLANK(custom:mark) && ISCHANGED(custom:mark)",
        "!ISBLANK(PRIORVALUE(custom:mark)) && ISBLANK(custom:pictures)",
        "ISCHANGED(custom:pictures) && ISCHANGED(custom:mark)",
    ]
    .into_iter()
    .enumerate()
    {
        rule(format!("taken_{n}"), condition)
            .await
            .unwrap_or_else(|error| panic!("{condition}: {error:?}"));
    }
    for (n, condition) in [
        "custom:mark = custom:mark",
        "custom:mark != NULL",
        "custom:pictures = 'x'",
        "TEXT(custom:mark) = 'x'",
        "LEN(custom:pictures) > 0",
        "CONTAINS(custom:mark, 'x')",
        "INCLUDES(custom:pictures, 'x')",
        "ISPICKVAL(custom:mark, 'x')",
        "ISBLANK(custom:mark & 'x')",
        "REGEX(custom:mark, 'x')",
        // Either would hand the files on to the ISBLANK around it, and from
        // there to anything.
        "ISBLANK(IF(TRUE, custom:mark, NULL))",
        "ISBLANK(BLANKVALUE(custom:mark, NULL))",
        "ISBLANK(CASE(1, 1, custom:mark, NULL))",
        "TEXT(PRIORVALUE(custom:mark)) = 'x'",
    ]
    .into_iter()
    .enumerate()
    {
        let refused = rule(format!("refused_{n}"), condition).await;
        assert!(refused.is_err(), "{condition}");
    }
    // Nor is one the value of a formula field.
    let formula = |formula: &str, kind: &str| {
        world.field(json!({
            "name": "worked_out", "label": "Worked out", "field_type": "formula",
            "formula": formula, "formula_type": kind,
        }))
    };
    for kind in ["text", "boolean"] {
        assert!(formula("custom:mark", kind).await.is_err());
        assert!(formula("IF(TRUE, custom:mark, NULL)", kind).await.is_err());
    }
    formula("ISBLANK(custom:mark)", "boolean")
        .await
        .expect("whether there is one");
}

#[tokio::test]
async fn nothing_but_a_member_sets_a_field_that_holds_files() {
    let world = World::new().await;
    for field in [PHOTOS, SIGNATURE] {
        // An automation, with any value of a type that could match.
        for formula in ["NULL", "'x'", field] {
            let refused = world
                .owner
                .create_automation(
                    NOTE,
                    from(json!({
                        "name": "sets_it", "trigger": "update", "timing": "before_save",
                        "actions": [{"type": "update_record",
                            "values": [{"field": field, "formula": formula}]}],
                    })),
                    context(),
                )
                .await
                .expect_err("refused");
            assert!(
                codes(&refused).contains(&"automations.field_invalid"),
                "{field} {formula}: {refused:?}"
            );
        }
        // A quick action's form or preset.
        for parts in [
            json!({"fields": [field]}),
            json!({"fields": ["name"], "presets": {field: null}}),
        ] {
            let mut action = body(json!({"name": "act", "label": "Act", "kind": "update"}));
            action.extend(body(parts));
            let refused = world
                .owner
                .create_quick_action(NOTE, from(Value::Object(action)), context())
                .await
                .expect_err("refused");
            assert_eq!(codes(&refused), ["quick_actions.field_not_allowed"]);
        }
        // A new record, which holds no file yet.
        let made_up = json!({"id": Uuid::now_v7()});
        let value = if field == PHOTOS {
            json!([made_up])
        } else {
            made_up
        };
        let refused = world
            .owner
            .create_record(NOTE, &body(json!({"name": "x", field: value})), context())
            .await
            .expect_err("refused");
        assert_eq!(codes(&refused), [file_values::FILE_UNKNOWN]);
        // A filter and an order.
        let refused = world
            .owner
            .list_records(
                NOTE,
                ListRecords {
                    filters: vec![(field.to_owned(), "x".to_owned())],
                    ..ListRecords::default()
                },
            )
            .await;
        assert!(refused.is_err(), "filtered by {field}");
        for rest in [
            format!("WHERE {field} = null"),
            format!("WHERE {field} != null"),
            format!("ORDER BY {field}"),
        ] {
            let refused = world
                .owner
                .query(QueryRequest {
                    q: format!("SELECT id FROM {NOTE} {rest}"),
                    ..QueryRequest::default()
                })
                .await;
            assert!(refused.is_err(), "{rest}");
        }
    }
}

#[tokio::test]
async fn a_photo_is_one_change_of_its_record() {
    let world = World::new().await;
    let note = world.note().await;
    let first = world.photo(&note, "a joint").await;
    let second = world.photo(&note, "a tap").await;
    let held = world.read(&note).await;
    assert_eq!(held.version, 3, "one version each");
    assert_eq!(ids(held.values.get(PHOTOS)), [first, second], "in order");
    let mut reference = held.values[PHOTOS][0].clone();
    let sha256 = reference["sha256"].take();
    assert_eq!(
        reference,
        json!({
            "id": first, "sha256": null, "bytes": 10, "width": 4, "height": 3,
            "type": "image/jpeg", "source": "camera",
            "added_at": "2027-01-01T09:00:00Z", "caption": "Of a joint",
        })
    );
    assert_eq!(sha256.as_str().map(str::len), Some(64));
    assert_eq!(
        world
            .files
            .read(first, FileVariant::Original)
            .await
            .expect("bytes"),
        jpeg("a joint")
    );

    // History says which photo came, by id and hash.
    let entries = world.history(&note).await;
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[1].field.as_deref(), Some(PHOTOS));
    assert_eq!(entries[1].version, Some(2));
    assert_eq!(entries[1].old_value, None);
    assert_eq!(
        entries[1].new_value,
        Some(json!({"added": [{"id": first, "sha256": sha256}]}))
    );

    // The audit entry names the file, the event only the field.
    let audit = world.rows("audit_log", "metadata").await;
    let names: Vec<&String> = audit
        .iter()
        .filter(|row| row.contains(&first.to_string()))
        .collect();
    assert_eq!(names.len(), 1);
    let entry: Value = serde_json::from_str(names[0]).expect("json");
    assert_eq!(entry["files"], json!({"added": [first], "removed": []}));
    assert!(!names[0].contains(sha256.as_str().expect("hash")));
    let events = world.rows("outbox", "envelope").await.join("\n");
    assert!(events.contains(PHOTOS));
    for secret in [first.to_string(), "Of a joint".to_owned()] {
        assert!(!events.contains(&secret), "{secret}");
    }

    // The key is nowhere but in the table that keeps it.
    let keys: Vec<String> = world.rows("record_files", "lower(hex(sealing_key))").await;
    assert_eq!(keys.len(), 2);
    let everywhere = [
        world.rows("records", "\"values\"").await,
        world
            .rows("record_history", "coalesce(new_value, '')")
            .await,
        audit,
        vec![events],
    ]
    .concat()
    .join("\n");
    for key in keys {
        assert!(!everywhere.to_lowercase().contains(&key));
    }
}

#[tokio::test]
async fn a_save_takes_only_files_its_own_field_holds() {
    let world = World::new().await;
    let (one, other) = (world.note().await, world.note().await);
    let theirs = world.photo(&other, "theirs").await;
    let mark = world.sign(&other, "Ana", None).await;
    let mine = world.photo(&one, "mine").await;
    let whole = world.read(&other).await.values[PHOTOS][0].clone();
    for value in [
        json!([{"id": theirs}]),
        json!([{"id": mine}, whole]),
        json!([{"id": mark}]),
        json!([{"id": Uuid::now_v7()}]),
    ] {
        let refused = world
            .update(&one, json!({PHOTOS: value}))
            .await
            .expect_err("another record's file");
        assert_eq!(codes(&refused), [file_values::FILE_UNKNOWN]);
    }
    for value in [
        json!({"id": mark}),
        world.read(&other).await.values[SIGNATURE].clone(),
    ] {
        let refused = world
            .update(&one, json!({SIGNATURE: value}))
            .await
            .expect_err("another record's signature");
        assert_eq!(codes(&refused), [file_values::FILE_UNKNOWN]);
    }
    // Nor one it held before.
    world
        .update(&one, json!({PHOTOS: []}))
        .await
        .expect("removed");
    let refused = world
        .update(&one, json!({PHOTOS: [{"id": mine}]}))
        .await
        .expect_err("removed files are put back by their own route");
    assert_eq!(codes(&refused), [file_values::FILE_UNKNOWN]);
    assert_eq!(ids(world.read(&other).await.values.get(PHOTOS)), [theirs]);
}

#[tokio::test]
async fn a_file_is_read_only_with_its_record_and_its_field() {
    let world = World::new().await;
    let (note, other) = (world.note().await, world.note().await);
    let photo = world.photo(&note, "a joint").await;
    let gone = world.photo(&note, "a tap").await;
    let mark = world.sign(&note, "Ana", None).await;
    world
        .update(&note, json!({PHOTOS: [{"id": photo}]}))
        .await
        .expect("removed");
    let held = |engine: &ObjectService, record: &Record, field: &'static str, file| {
        let (engine, record) = (engine.clone(), record.public_id.clone());
        async move { engine.held_file(NOTE, &record, field, file).await }
    };
    let removed = |engine: &ObjectService, record: &Record, field: &'static str, file| {
        let (engine, record) = (engine.clone(), record.public_id.clone());
        async move { engine.removed_file(NOTE, &record, field, file).await }
    };
    let owner = &world.owner;
    assert_eq!(
        held(owner, &note, PHOTOS, photo).await.expect("photo"),
        "image/jpeg"
    );
    assert_eq!(
        held(owner, &note, SIGNATURE, mark).await.expect("mark"),
        "image/png"
    );
    assert_eq!(
        removed(owner, &note, PHOTOS, gone).await.expect("gone"),
        "image/jpeg"
    );

    // Through a record, a field or a state that does not hold it.
    for (record, field, file) in [
        (&other, PHOTOS, photo),
        (&note, SIGNATURE, photo),
        (&note, PHOTOS, mark),
        (&note, PHOTOS, gone),
        (&note, "custom:text", photo),
        (&note, "custom:none", photo),
        (&note, PHOTOS, Uuid::now_v7()),
    ] {
        assert!(matches!(
            held(owner, record, field, file).await,
            Err(ObjectError::NotFound)
        ));
    }
    for (record, field, file) in [
        (&other, PHOTOS, gone),
        (&note, SIGNATURE, gone),
        (&note, PHOTOS, photo),
        (&note, PHOTOS, Uuid::now_v7()),
    ] {
        assert!(matches!(
            removed(owner, record, field, file).await,
            Err(ObjectError::NotFound)
        ));
    }

    // Without the record: a member of no role sees none.
    let stranger = world.member(&[]);
    assert!(matches!(
        held(&stranger, &note, PHOTOS, photo).await,
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(
        removed(&stranger, &note, PHOTOS, gone).await,
        Err(ObjectError::NotFound)
    ));
    // Without the right to change it: a reader sees what is held, and is
    // refused what was removed whether or not it is there.
    let reader = world.member(&[RECORDS_VIEW_ALL_PERMISSION]);
    held(&reader, &note, PHOTOS, photo).await.expect("a reader");
    for file in [gone, Uuid::now_v7()] {
        assert!(matches!(
            removed(&reader, &note, PHOTOS, file).await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            reader
                .restore_file(NOTE, &note.public_id, PHOTOS, file, context())
                .await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(matches!(
            reader
                .erase_removed_file(NOTE, &note.public_id, PHOTOS, file, context())
                .await,
            Err(ObjectError::PermissionDenied)
        ));
    }
    assert!(matches!(
        reader.removed_files(NOTE, &note.public_id, PHOTOS).await,
        Err(ObjectError::PermissionDenied)
    ));
    assert!(matches!(
        reader.file_target(NOTE, &note.public_id, PHOTOS).await,
        Err(ObjectError::PermissionDenied)
    ));

    // The field asks for more than the record does.
    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let field = object.field(PHOTOS).expect("photos");
    world
        .owner
        .update_field(
            NOTE,
            PHOTOS,
            from(json!({"expected_version": field.version, "write_permission": "notes.pictures.write"})),
            context(),
        )
        .await
        .expect("write permission");
    let refused = [
        removed(owner, &note, PHOTOS, gone).await.map(|_| ()),
        owner
            .removed_files(NOTE, &note.public_id, PHOTOS)
            .await
            .map(|_| ()),
        owner
            .restore_file(NOTE, &note.public_id, PHOTOS, gone, context())
            .await
            .map(|_| ()),
        owner
            .file_target(NOTE, &note.public_id, PHOTOS)
            .await
            .map(|_| ()),
    ];
    for refused in refused {
        assert!(
            matches!(refused, Err(ObjectError::Refused(FIELD_NOT_WRITABLE, _))),
            "{refused:?}"
        );
    }
    held(owner, &note, PHOTOS, photo).await.expect("still read");

    // Of an object whose records are private, a member who may read it in
    // general sees no file of a record that was not shared with them.
    let (object, _) = owner.describe(NOTE).await.expect("object");
    owner
        .update_object(
            NOTE,
            from(json!({"expected_version": object.version, "sharing_model": "private"})),
            context(),
        )
        .await
        .expect("private");
    let role = Uuid::now_v7();
    let every = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    owner
        .set_object_permission(NOTE, role, every, context())
        .await
        .expect("role");
    let colleague = ObjectService::new(
        world.store.clone(),
        ObjectCaller::new(world.tenant, Uuid::now_v7(), BTreeSet::new(), vec![role]),
    );
    assert!(matches!(
        held(&colleague, &note, PHOTOS, photo).await,
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(
        removed(&colleague, &note, PHOTOS, gone).await,
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(
        colleague
            .file_target(NOTE, &note.public_id, SIGNATURE)
            .await,
        Err(ObjectError::NotFound)
    ));

    // In the recycle bin nothing is read, and undeleting brings it back.
    let binned = world.read(&note).await;
    let binned = owner
        .delete_record(NOTE, &note.public_id, binned.version, context())
        .await
        .expect("deleted");
    assert!(matches!(
        held(owner, &note, PHOTOS, photo).await,
        Err(ObjectError::NotFound)
    ));
    owner
        .undelete_record(NOTE, &note.public_id, binned.version, context())
        .await
        .expect("undeleted");
    held(owner, &note, PHOTOS, photo).await.expect("back");
}

/// Everything a member may ask answers the same of a field that may not be
/// read as of one the object does not have.
#[tokio::test]
async fn a_field_the_member_may_not_read_is_told_of_nowhere() {
    let world = World::new().await;
    let note = world.note().await;
    let photo = world.photo(&note, "a joint").await;
    let mark = world.sign(&note, "Ana", None).await;
    let gone = world.photo(&note, "a tap").await;
    world
        .update(&note, json!({PHOTOS: [{"id": photo}], "custom:text": "x"}))
        .await
        .expect("removed");
    let member = world.member(&[RECORDS_MODIFY_ALL_PERMISSION]);
    let changed = |engine: ObjectService| {
        let id = note.public_id.clone();
        async move {
            engine
                .changed_after_signing(NOTE, &id, SIGNATURE)
                .await
                .expect("changes")
                .fields
        }
    };
    assert_eq!(changed(member.clone()).await, [PHOTOS, "custom:text"]);
    for name in [PHOTOS, SIGNATURE] {
        if name == SIGNATURE {
            // The photos are hidden by now, and the signature is not yet.
            assert_eq!(changed(member.clone()).await, ["custom:text"]);
        }
        let (object, _) = world.owner.describe(NOTE).await.expect("object");
        let field = object.field(name).expect("field");
        world
            .owner
            .update_field(
                NOTE,
                name,
                from(json!({"expected_version": field.version, "read_permission": "notes.held.read"})),
                context(),
            )
            .await
            .expect("read permission");
    }
    // A member who may change every record but does not hold that permission.
    let engine = &member;
    let none = "custom:none";
    let version = note.version;
    for (field, file) in [(PHOTOS, photo), (PHOTOS, gone), (SIGNATURE, mark)] {
        let seen = |field: &'static str| {
            let id = note.public_id.clone();
            async move {
                let mut answers = vec![
                    format!("{:?}", engine.file_target(NOTE, &id, field).await.err()),
                    format!("{:?}", engine.held_file(NOTE, &id, field, file).await),
                    format!("{:?}", engine.removed_files(NOTE, &id, field).await),
                    format!("{:?}", engine.removed_file(NOTE, &id, field, file).await),
                    format!(
                        "{:?}",
                        engine.restore_file(NOTE, &id, field, file, context()).await
                    ),
                    format!(
                        "{:?}",
                        engine
                            .erase_removed_file(NOTE, &id, field, file, context())
                            .await
                    ),
                    format!("{:?}", engine.changed_after_signing(NOTE, &id, field).await),
                ];
                for value in [Value::Null, json!([{"id": file}]), json!({"id": file})] {
                    answers.push(format!(
                        "{:?}",
                        engine
                            .update_record(
                                NOTE,
                                &id,
                                version,
                                &body(json!({field: value.clone()})),
                                context()
                            )
                            .await
                    ));
                    answers.push(format!(
                        "{:?}",
                        engine
                            .create_record(
                                NOTE,
                                &body(json!({"name": "x", field: value})),
                                context()
                            )
                            .await
                    ));
                }
                for q in [
                    format!("SELECT {field} FROM {NOTE}"),
                    format!("SELECT id FROM {NOTE} WHERE {field} = null"),
                    format!("SELECT id FROM {NOTE} ORDER BY {field}"),
                ] {
                    let request = QueryRequest {
                        q,
                        ..QueryRequest::default()
                    };
                    answers.push(format!("{:?}", engine.query(request).await));
                }
                answers
                    .into_iter()
                    .map(|answer| answer.replace(field, "FIELD"))
                    .collect::<Vec<_>>()
            }
        };
        // The version is an old one, so that a refusal that came after it
        // would answer a conflict.
        let (hidden, missing) = (seen(field).await, seen(none).await);
        for (hidden, missing) in hidden.iter().zip(&missing) {
            // A query says where in its text, which the names' lengths move.
            let plain = |text: &str| {
                text.chars()
                    .filter(|c| !c.is_ascii_digit())
                    .collect::<String>()
            };
            assert_eq!(plain(hidden), plain(missing), "{field}");
        }
    }
    // What lists fields, values and changes leaves them out.
    let (object, _) = engine.describe(NOTE).await.expect("object");
    assert!(object.field(PHOTOS).is_none() && object.field(SIGNATURE).is_none());
    let read = engine
        .get_record(NOTE, &note.public_id, true)
        .await
        .expect("record");
    let history = engine
        .record_history(NOTE, &note.public_id, None, None)
        .await
        .expect("history");
    let mut told = vec![format!("{:?}", read.values), format!("{history:?}")];
    let page = engine
        .list_records(NOTE, ListRecords::default())
        .await
        .expect("list");
    told.push(format!("{:?}", page.records));
    let changes = engine
        .list_changes(None, Some(200), None)
        .await
        .expect("changes");
    told.push(format!("{:?}", changes.changes));
    for told in told {
        for secret in [
            PHOTOS,
            SIGNATURE,
            &photo.to_string(),
            &gone.to_string(),
            &mark.to_string(),
            "Of a joint",
            "Ana",
        ] {
            assert!(!told.contains(secret), "{secret} in {told}");
        }
    }
    // Not even one who may delete the field learns that it has files.
    for field in [Some(PHOTOS), Some(SIGNATURE), None] {
        assert!(
            matches!(
                world.owner.files_going_with(NOTE, field).await,
                Err(ObjectError::PermissionDenied)
            ),
            "how many files are in {field:?}"
        );
    }
}

#[tokio::test]
async fn a_caption_and_a_signer_are_in_no_search() {
    let world = World::new().await;
    let note = world.note().await;
    world.photo(&note, "zanzibar").await;
    world.sign(&note, "Quetzalcoatl", None).await;
    for words in ["zanzibar", "Quetzalcoatl", "camera", "jpeg"] {
        let found = world
            .owner
            .search(SearchRequest {
                q: words.into(),
                ..SearchRequest::default()
            })
            .await
            .expect("search");
        assert!(
            found.iter().all(|group| group.records.is_empty()),
            "{words}"
        );
    }
}

#[tokio::test]
async fn a_removed_photo_waits_and_can_be_put_back_or_erased() {
    let world = World::new().await;
    let note = world.note().await;
    let (first, second, third) = (
        world.photo(&note, "one").await,
        world.photo(&note, "two").await,
        world.photo(&note, "three").await,
    );
    assert_eq!(
        world
            .owner
            .files_going_with(NOTE, Some(PHOTOS))
            .await
            .expect("count"),
        3
    );
    world.at(day(1));
    world
        .update(&note, json!({PHOTOS: [{"id": third}]}))
        .await
        .expect("two removed");
    // The notice, the count before a deletion and the list agree.
    assert_eq!(
        world
            .owner
            .files_going_with(NOTE, Some(PHOTOS))
            .await
            .expect("count"),
        1
    );
    let status = world.owner.removal_status().await.expect("status");
    assert!(status.notice);
    assert_eq!(status.files[0].files, 2);
    let removed = world.removed(&note, PHOTOS).await;
    assert_eq!(removed.len(), 2);
    for (file, caption) in [(first, "Of one"), (second, "Of two")] {
        assert!(removed
            .iter()
            .any(|one| one.reference["id"] == json!(file)
                && one.reference["caption"] == json!(caption)));
    }
    assert!(removed.iter().all(|one| one.removed_at == day(1)));
    assert!(
        removed.iter().all(|one| one.erased_from.is_none()),
        "nothing is erased before the member was told"
    );
    let status = world
        .owner
        .removal_told(&[], &[NOTE.to_owned()], true)
        .await
        .expect("told");
    assert!(status.set);
    let removed = world.removed(&note, PHOTOS).await;
    assert!(
        removed.iter().all(|one| one.erased_from == Some(day(23))),
        "the removal date makes the 15 days longer: {removed:?}"
    );

    // Put back, last, as a change with its own history.
    let restored = world
        .owner
        .restore_file(NOTE, &note.public_id, PHOTOS, first, context())
        .await
        .expect("restored");
    assert_eq!(ids(restored.values.get(PHOTOS)), [third, first]);
    assert_eq!(restored.values[PHOTOS][1]["caption"], json!("Of one"));
    world
        .owner
        .held_file(NOTE, &note.public_id, PHOTOS, first)
        .await
        .expect("read as before");
    assert!(matches!(
        world
            .owner
            .restore_file(NOTE, &note.public_id, PHOTOS, first, context())
            .await,
        Err(ObjectError::NotFound)
    ));
    let entry = &world.history(&note).await[0];
    assert_eq!(entry.version, Some(restored.version));
    assert_eq!(
        entry.new_value.as_ref().expect("change")["added"][0]["id"],
        json!(first)
    );

    // Deleted now: its key and what it said go with the commit.
    world
        .owner
        .erase_removed_file(NOTE, &note.public_id, PHOTOS, second, context())
        .await
        .expect("erased");
    assert!(world.removed(&note, PHOTOS).await.is_empty());
    assert!(world
        .files
        .read(second, FileVariant::Original)
        .await
        .is_err());
    let references = world.rows("record_files", "coalesce(reference, '')").await;
    assert!(references.iter().all(String::is_empty), "{references:?}");
    let audit = world.rows("audit_log", "action || metadata").await;
    assert!(audit
        .iter()
        .any(|row| row.starts_with("records.record.file_erased")
            && row.contains(&second.to_string())));
    for file in [second, first] {
        assert!(
            matches!(
                world
                    .owner
                    .erase_removed_file(NOTE, &note.public_id, PHOTOS, file, context())
                    .await,
                Err(ObjectError::NotFound)
            ),
            "erased already, or held"
        );
    }

    // One left alone goes with the purge, reference and all, on the day
    // its list said.
    world
        .update(&note, json!({PHOTOS: [{"id": first}]}))
        .await
        .expect("removed");
    let goes = world.removed(&note, PHOTOS).await[0]
        .erased_from
        .expect("a day");
    let purge = || async {
        world
            .owner
            .purge_own_batch(&mut PurgeRun::default())
            .await
            .expect("purge")
    };
    for next in 2..=22 {
        world.at(day(next));
        purge().await;
    }
    world.at(goes - TimeDelta::seconds(1));
    purge().await;
    assert_eq!(world.removed(&note, PHOTOS).await.len(), 1, "not before");
    world.at(goes + TimeDelta::seconds(1));
    assert!(matches!(purge().await, OwnPurge::Ran { files: 1, .. }));
    assert!(world.removed(&note, PHOTOS).await.is_empty());
    let references = world.rows("record_files", "coalesce(reference, '')").await;
    assert!(references.iter().all(String::is_empty));
    assert_eq!(ids(world.read(&note).await.values.get(PHOTOS)), [first]);
}

#[tokio::test]
async fn a_field_holds_as_many_photos_as_it_may() {
    let world = World::new().await;
    let note = world.note().await;
    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let field = object.field(PHOTOS).expect("photos");
    world
        .owner
        .update_field(
            NOTE,
            PHOTOS,
            from(json!({"expected_version": field.version, "max_length": 2})),
            context(),
        )
        .await
        .expect("two at most");
    let first = world.photo(&note, "one").await;
    world.photo(&note, "two").await;
    let mut third = world.prepared_photo(&note, "three").await;
    let Err(Unsaved::Refused(refused)) = third.save(&world.files).await else {
        panic!("a third is refused");
    };
    assert_eq!(codes(&refused), [TOO_MANY_FILES]);
    assert_eq!(world.on_disk(), 4, "and its file is gone");
    // One put back counts.
    let left: Vec<Value> = world.read(&note).await.values[PHOTOS]
        .as_array()
        .expect("list")[1..]
        .to_vec();
    world
        .update(&note, json!({PHOTOS: left}))
        .await
        .expect("removed");
    world.photo(&note, "three").await;
    let refused = world
        .owner
        .restore_file(NOTE, &note.public_id, PHOTOS, first, context())
        .await
        .expect_err("full");
    assert_eq!(codes(&refused), [TOO_MANY_FILES]);
}

#[tokio::test]
async fn a_signature_is_set_by_the_engine_and_replaced_only_as_asked() {
    let world = World::new().await;
    let note = world.note().await;
    let mark = world.sign(&note, " João Ferreira ", None).await;
    let held = world.read(&note).await;
    let reference = held.values[SIGNATURE].clone();
    assert_eq!(reference["signer"], json!("João Ferreira"));
    assert_eq!(reference["signed_at"], json!("2027-01-01T09:00:00Z"));
    assert_eq!(reference["version"], json!(held.version));
    let entry = &world.history(&note).await[0];
    assert_eq!(entry.field.as_deref(), Some(SIGNATURE));
    assert_eq!(entry.new_value.as_ref(), Some(&reference), "with its hash");

    // No other goes in its place unless the member was asked about this one.
    for replaces in [None, Some(Uuid::now_v7())] {
        let mut save = world.prepared_signature(&note, "Rui", replaces).await;
        let Err(Unsaved::Refused(refused)) = save.save(&world.files).await else {
            panic!("refused");
        };
        assert_eq!(codes(&refused), [SIGNATURE_CHANGED]);
    }
    assert_eq!(world.on_disk(), 1, "neither left its image");
    let mut save = world.prepared_signature(&note, "Rui", Some(mark)).await;
    let new = save.save(&world.files).await.expect("replaced").id;
    let entry = &world.history(&note).await[0];
    assert_eq!(entry.old_value.as_ref(), Some(&reference));
    assert_eq!(entry.new_value.as_ref().expect("new")["id"], json!(new));

    // The one replaced can be seen, not put back or hurried away.
    let removed = world.removed(&note, SIGNATURE).await;
    assert_eq!(removed[0].reference, reference);
    world
        .owner
        .removed_file(NOTE, &note.public_id, SIGNATURE, mark)
        .await
        .expect("seen");
    let refused = world
        .owner
        .restore_file(NOTE, &note.public_id, SIGNATURE, mark, context())
        .await
        .expect_err("refused");
    assert_eq!(codes(&refused), [SIGNATURE_NOT_RESTORED]);
    let refused = world
        .owner
        .erase_removed_file(NOTE, &note.public_id, SIGNATURE, mark, context())
        .await
        .expect_err("refused");
    assert_eq!(codes(&refused), [SIGNATURE_NOT_RESTORED]);

    // An ordinary save removes it, and leaves it on the way through.
    world
        .update(&note, json!({"custom:text": "x"}))
        .await
        .expect("saved");
    assert_eq!(ids(world.read(&note).await.values.get(SIGNATURE)), [new]);
    let after = world
        .update(&note, json!({SIGNATURE: null}))
        .await
        .expect("removed");
    assert!(!after.values.contains_key(SIGNATURE));
    assert_eq!(world.removed(&note, SIGNATURE).await.len(), 2);

    for signer in ["  ", "a\nb", &"a".repeat(256)] {
        let target = world
            .owner
            .file_target(NOTE, &note.public_id, SIGNATURE)
            .await
            .expect("target");
        let refused = world.owner.new_file(
            &world.files,
            target,
            CleanImage::signature(png("x"), (4, 3)).expect("signature"),
            FileDetails::Signature {
                signer: signer.into(),
                replaces: None,
            },
            context(),
        );
        assert!(matches!(
            refused,
            Err(Unprepared::Objects(ObjectError::Validation(_)))
        ));
    }
}

#[tokio::test]
async fn what_changed_after_signing_goes_by_versions_with_the_clock_turned_back() {
    let world = World::new().await;
    let note = world.note().await;
    world
        .update(&note, json!({"custom:text": "before"}))
        .await
        .expect("before");
    // Prepared, and saved only after another edit, as when the phone locked.
    let mut save = world.prepared_signature(&note, "Ana", None).await;
    world.sign(&note, "Rui", None).await;
    assert!(world.changed(&note).await.is_empty(), "nothing since");
    let rui = ids(world.read(&note).await.values.get(SIGNATURE))[0];

    // A year back: every time is now before the signature's.
    world.at(day(-365));
    world
        .update(&note, json!({"custom:text": "after"}))
        .await
        .expect("after");
    assert_eq!(world.changed(&note).await, ["custom:text"]);
    world
        .update(&note, json!({"name": "Renamed"}))
        .await
        .expect("renamed");
    world.photo(&note, "a joint").await;
    let changes = world
        .owner
        .changed_after_signing(NOTE, &note.public_id, SIGNATURE)
        .await
        .expect("changes");
    assert_eq!(
        changes,
        ChangedAfterSigning {
            signature: Some(rui),
            tracked: true,
            fields: vec![PHOTOS.into(), "custom:text".into(), "name".into()],
            unrecorded: false,
        }
    );

    // A new signature starts again, whatever its time.
    let ana = world.sign(&note, "Ana", Some(rui)).await;
    assert!(world.changed(&note).await.is_empty());
    world
        .update(&note, json!({SIGNATURE: null}))
        .await
        .expect("removed");
    let none = world
        .owner
        .changed_after_signing(NOTE, &note.public_id, SIGNATURE)
        .await
        .expect("changes");
    assert_eq!((none.signature, none.fields.len()), (None, 0));
    // The first one signed at version 2 and saved now shows what changed in
    // between, not only since it was saved.
    save.save(&world.files).await.expect("saved at last");
    assert_eq!(
        world.changed(&note).await,
        [PHOTOS, "custom:text", "name"],
        "signed before {ana} and all of it"
    );
}

#[tokio::test]
async fn a_rule_can_fix_a_signature_and_a_refused_photo_leaves_nothing() {
    let world = World::new().await;
    world
        .field(json!({"name": "done", "label": "Done", "field_type": "boolean"}))
        .await
        .expect("done");
    for (name, condition) in [
        (
            "keep_the_signature",
            "custom:done && ISCHANGED(custom:mark) && !ISBLANK(PRIORVALUE(custom:mark))",
        ),
        (
            "no_new_pictures",
            "custom:done && ISCHANGED(custom:pictures) && !ISBLANK(custom:pictures)",
        ),
    ] {
        world
            .owner
            .create_validation_rule(
                NOTE,
                from(json!({"name": name, "condition": condition, "message": "It is done"})),
                context(),
            )
            .await
            .expect("rule");
    }
    let note = world.note().await;
    let photo = world.photo(&note, "a joint").await;
    world
        .update(&note, json!({"custom:done": true}))
        .await
        .expect("done");
    let version = world.read(&note).await.version;
    let mut save = world.prepared_photo(&note, "a tap").await;
    for _ in 0..2 {
        let Err(Unsaved::Refused(refused)) = save.save(&world.files).await else {
            panic!("the rule refuses it, each time");
        };
        assert!(matches!(refused, ObjectError::Validation(_)));
    }
    assert_eq!(world.on_disk(), 2, "only the first photo and its preview");
    assert_eq!(world.read(&note).await.version, version);
    // A first signature may still come, and is then fixed.
    let mark = world.sign(&note, "Ana", None).await;
    for change in [
        json!({SIGNATURE: null}),
        json!({SIGNATURE: null, "custom:text": "x"}),
    ] {
        assert!(world.update(&note, change).await.is_err());
    }
    let mut save = world.prepared_signature(&note, "Rui", Some(mark)).await;
    assert!(matches!(
        save.save(&world.files).await,
        Err(Unsaved::Refused(ObjectError::Validation(_)))
    ));
    assert_eq!(ids(world.read(&note).await.values.get(SIGNATURE)), [mark]);
    // Taking a photo away and its caption are not adding one.
    world
        .update(&note, json!({PHOTOS: null}))
        .await
        .expect("removed after it is done");
    assert_eq!(
        ids(Some(&world.removed(&note, PHOTOS).await[0].reference)),
        [photo]
    );
}

impl World {
    async fn history_kept(&self, field: Option<&str>, on: bool) {
        let (object, _) = self.owner.describe(NOTE).await.expect("object");
        let version = field.map_or(object.version, |field| {
            object.field(field).expect("field").version
        });
        let change = json!({"expected_version": version, "track_history": on});
        match field {
            None => {
                self.owner
                    .update_object(NOTE, from(change), context())
                    .await
                    .expect("object");
            }
            Some(field) => {
                self.owner
                    .update_field(NOTE, field, from(change), context())
                    .await
                    .expect("field");
            }
        }
    }

    async fn changes(&self, engine: &ObjectService, record: &Record) -> ChangedAfterSigning {
        engine
            .changed_after_signing(NOTE, &record.public_id, SIGNATURE)
            .await
            .expect("changes")
    }

    /// Changes the workspace's file behind the engine.
    async fn sql(&self, sql: &str, values: &[String]) {
        let pool = self.databases.pool(self.tenant).await.expect("pool");
        let mut query = sqlx::query(sql);
        for value in values {
            query = query.bind(value);
        }
        query.execute(&pool).await.expect("sql");
    }
}

/// Turning history off, editing and turning it on again does not make a
/// signature look untouched.
#[tokio::test]
async fn what_history_did_not_record_after_signing_is_said() {
    for field in [None, Some("custom:text")] {
        let world = World::new().await;
        let note = world.note().await;
        world.sign(&note, "Ana", None).await;
        let of = |tracked, fields: &[&str], unrecorded| {
            (
                tracked,
                fields.iter().map(|one| (*one).to_owned()).collect(),
                unrecorded,
            )
        };
        let seen = || async {
            let changes = world.changes(&world.owner, &note).await;
            (changes.tracked, changes.fields, changes.unrecorded)
        };
        world.history_kept(field, false).await;
        assert_eq!(seen().await, of(field.is_some(), &[], false), "{field:?}");
        world
            .update(&note, json!({"custom:text": "after"}))
            .await
            .expect("edited");
        world.history_kept(field, true).await;
        assert_eq!(seen().await, of(true, &[], true), "{field:?}");
        world
            .update(&note, json!({"custom:text": "later"}))
            .await
            .expect("edited");
        assert_eq!(seen().await, of(true, &["custom:text"], true), "{field:?}");
        // Saved without a change, and signed again, there is nothing to say.
        let held = ids(world.read(&note).await.values.get(SIGNATURE))[0];
        world.sign(&note, "Ana", Some(held)).await;
        world
            .update(&note, json!({"custom:text": "later"}))
            .await
            .expect("saved");
        assert_eq!(seen().await, of(true, &[], false), "{field:?}");
    }
}

/// One save that history told only half of.
#[tokio::test]
async fn a_save_history_records_in_part_is_said_to_be_so() {
    let world = World::new().await;
    world
        .field(json!({"name": "plain", "label": "Plain", "field_type": "text"}))
        .await
        .expect("a field that keeps no history");
    let note = world.note().await;
    world.sign(&note, "Ana", None).await;
    world
        .update(&note, json!({"custom:text": "x", "custom:plain": "x"}))
        .await
        .expect("edited");
    let changes = world.changes(&world.owner, &note).await;
    assert_eq!(changes.fields, ["custom:text"]);
    assert!(changes.unrecorded);
    // A member who may not read the other field is not told that there was
    // more, as they are not told of its history.
    let member = world.member(&[RECORDS_MODIFY_ALL_PERMISSION]);
    assert!(world.changes(&member, &note).await.unrecorded);
    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let version = object.field("custom:plain").expect("field").version;
    world
        .owner
        .update_field(
            NOTE,
            "custom:plain",
            from(json!({"expected_version": version, "read_permission": "notes.plain.read"})),
            context(),
        )
        .await
        .expect("hidden");
    let changes = world.changes(&member, &note).await;
    assert_eq!(changes.fields, ["custom:text"]);
    assert!(!changes.unrecorded, "told of a hidden field");
}

/// Name, owner and notes count too, and a field no longer there does not.
#[tokio::test]
async fn deleted_fields_and_notes_turned_off_are_not_said_to_have_changed() {
    let world = World::new().await;
    let notes = |on: bool| {
        let world = &world;
        async move {
            let (object, _) = world.owner.describe(NOTE).await.expect("object");
            let change = json!({"expected_version": object.version, "notes_enabled": on});
            world
                .owner
                .update_object(NOTE, from(change), context())
                .await
                .expect("notes");
        }
    };
    let delete = |name: &'static str| {
        let world = &world;
        async move {
            let (object, _) = world.owner.describe(NOTE).await.expect("object");
            let version = object.field(name).expect("field").version;
            world
                .owner
                .delete_field(NOTE, name, version, context())
                .await
                .expect("deleted");
        }
    };
    notes(true).await;
    for name in ["plain", "other"] {
        world
            .field(json!({"name": name, "label": "Plain", "field_type": "text"}))
            .await
            .expect("field");
    }
    let note = world.note().await;
    world.sign(&note, "Ana", None).await;
    world
        .update(
            &note,
            json!({"custom:text": "x", "custom:plain": "x", "notes": "x"}),
        )
        .await
        .expect("edited");
    let seen = || async {
        let changes = world.changes(&world.owner, &note).await;
        (changes.fields, changes.unrecorded)
    };
    assert_eq!(
        seen().await,
        (vec!["custom:text".to_owned(), "notes".to_owned()], true)
    );
    notes(false).await;
    assert_eq!(seen().await, (vec!["custom:text".to_owned()], true));
    delete("custom:text").await;
    assert_eq!(seen().await, (Vec::new(), true));
    delete("custom:plain").await;
    assert_eq!(seen().await, (Vec::new(), false));
    // Notes changed without history: only while they are shown.
    notes(true).await;
    world.history_kept(None, false).await;
    let held = ids(world.read(&note).await.values.get(SIGNATURE))[0];
    world.sign(&note, "Ana", Some(held)).await;
    world
        .update(&note, json!({"notes": "y"}))
        .await
        .expect("notes");
    assert_eq!(seen().await, (Vec::new(), true));
    notes(false).await;
    assert_eq!(seen().await, (Vec::new(), false));
    world
        .update(&note, json!({"name": "Renamed"}))
        .await
        .expect("renamed");
    assert_eq!(seen().await, (Vec::new(), true));
}

/// A signature's own history is kept whatever the object keeps.
#[tokio::test]
async fn a_signature_does_not_vanish_silently_while_history_is_off() {
    let world = World::new().await;
    world.history_kept(None, false).await;
    let note = world.note().await;
    let mark = world.sign(&note, "Ana", None).await;
    world
        .update(&note, json!({SIGNATURE: null, "custom:text": "x"}))
        .await
        .expect("removed");
    let entries = world.history(&note).await;
    let told: Vec<_> = entries
        .iter()
        .map(|entry| (entry.field.as_deref(), entry.version))
        .collect();
    assert_eq!(
        told,
        [(Some(SIGNATURE), Some(3)), (Some(SIGNATURE), Some(2))]
    );
    assert_eq!(ids(entries[0].old_value.as_ref()), [mark]);
    assert_eq!(entries[0].new_value, None);
}

#[tokio::test]
async fn a_signature_is_of_the_version_that_was_shown() {
    let world = World::new().await;
    let note = world.note().await;
    for text in ["one", "two"] {
        world
            .update(&note, json!({"custom:text": text}))
            .await
            .expect("edited");
    }
    let target = || async {
        world
            .owner
            .file_target(NOTE, &note.public_id, SIGNATURE)
            .await
            .expect("target")
    };
    for shown in [i64::MIN, -1, 0, 4, i64::MAX] {
        let refused = target().await.shown_at(shown).expect_err("no such version");
        assert_eq!(codes(&refused), [SHOWN_VERSION_INVALID], "{shown}");
    }
    let mut held = None;
    for (shown, changed) in [(Some(2), &["custom:text"][..]), (Some(4), &[]), (None, &[])] {
        let mut to = target().await;
        if let Some(shown) = shown {
            to = to.shown_at(shown).expect("a version it had");
        }
        let mut save = world
            .owner
            .new_file(
                &world.files,
                to,
                CleanImage::signature(png("Ana"), (4, 3)).expect("signature"),
                FileDetails::Signature {
                    signer: "Ana".into(),
                    replaces: held,
                },
                context(),
            )
            .expect("prepared");
        held = Some(save.save(&world.files).await.expect("saved").id);
        assert_eq!(world.changed(&note).await, changed, "{shown:?}");
    }
}

#[tokio::test]
async fn an_assistant_adds_puts_back_and_erases_no_file() {
    let world = World::new().await;
    let note = world.note().await;
    let photo = world.photo(&note, "a joint").await;
    world
        .update(&note, json!({PHOTOS: []}))
        .await
        .expect("removed");
    let assistant = world.owner.clone().with_assistant_marker(AssistantMarker {
        assistant: Assistant::Siri,
        quick_action: None,
    });
    let answers = [
        assistant
            .file_target(NOTE, &note.public_id, PHOTOS)
            .await
            .map(|_| ()),
        assistant
            .restore_file(NOTE, &note.public_id, PHOTOS, photo, context())
            .await
            .map(|_| ()),
        assistant
            .erase_removed_file(NOTE, &note.public_id, PHOTOS, photo, context())
            .await,
    ];
    for answer in answers {
        assert!(
            matches!(answer, Err(ObjectError::PermissionDenied)),
            "{answer:?}"
        );
    }
    assert_eq!(world.removed(&note, PHOTOS).await.len(), 1);
}

/// Between asking and saving, the record's or the field's name can have
/// come to mean another.
#[tokio::test]
async fn a_file_is_added_only_where_it_was_meant_to_go() {
    let world = World::new().await;
    world
        .field(json!({"name": "others", "label": "Others", "field_type": "photos"}))
        .await
        .expect("field");
    let (one, other) = (world.note().await, world.note().await);
    let swap = |table: &'static str, column: &'static str, names: [String; 2]| {
        let world = &world;
        async move {
            let steps = [
                [&names[0], "swapped"],
                [&names[1], &names[0]],
                ["swapped", &names[1]],
            ];
            for step in steps {
                world
                    .sql(
                        &format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1"),
                        &step.map(str::to_owned),
                    )
                    .await;
            }
        }
    };
    for (table, column, names) in [
        (
            "records",
            "public_id",
            [one.public_id.clone(), other.public_id.clone()],
        ),
        (
            "field_definitions",
            "api_name",
            [PHOTOS.to_owned(), "custom:others".to_owned()],
        ),
    ] {
        let mut save = world.prepared_photo(&one, table).await;
        swap(table, column, names.clone()).await;
        assert!(
            matches!(
                save.save(&world.files).await,
                Err(Unsaved::Refused(ObjectError::NotFound))
            ),
            "{table}"
        );
        assert_eq!(world.on_disk(), 0);
        swap(table, column, names).await;
    }
    for record in [&one, &other] {
        assert_eq!(world.read(record).await.version, 1);
    }
}

/// An import replaces a record with how it is elsewhere, without files.
#[tokio::test]
async fn files_an_import_takes_from_a_record_wait_to_be_erased() {
    let world = World::new().await;
    let note = world.note().await;
    let photo = world.photo(&note, "a joint").await;
    let mark = world.sign(&note, "Ana", None).await;
    let held = world.read(&note).await;
    let imported = platform_objects::import::ImportedRecord {
        id: held.id,
        public_id: held.public_id.clone(),
        values: body(json!({"name": "As it is there"})),
        owner_id: held.owner_id,
        version: held.version + 1,
        created_at: held.created_at,
        created_by: held.created_by,
        updated_at: held.updated_at,
        updated_by: held.updated_by,
        archived_at: None,
        deleted_at: None,
        history: Vec::new(),
    };
    world.at(day(3));
    ObjectService::new(
        world.store.clone(),
        ObjectCaller::migrator(world.tenant, Uuid::now_v7()),
    )
    .with_own_recycle_bin(world.clock.clone())
    .replace_imported_records(NOTE, vec![imported], 9, context())
    .await
    .expect("replaced");
    for (field, file) in [(PHOTOS, photo), (SIGNATURE, mark)] {
        let removed = world.removed(&note, field).await;
        assert_eq!(removed.len(), 1, "{field}");
        assert_eq!(removed[0].reference["id"], json!(file));
        assert_eq!(removed[0].removed_at, day(3));
    }
}

/// Removing a file reads the clock, as deleting a record does, so that a
/// clock set wrong then is noticed when it is set right.
#[tokio::test]
async fn removing_a_file_notes_the_clock() {
    let world = World::new().await;
    let note = world.note().await;
    world.photo(&note, "a joint").await;
    assert!(world
        .rows("recycle_bin_removal", "seen_at")
        .await
        .is_empty());
    world.at(day(5));
    world
        .update(&note, json!({"custom:text": "x"}))
        .await
        .expect("no file goes");
    assert!(world
        .rows("recycle_bin_removal", "seen_at")
        .await
        .is_empty());
    world
        .update(&note, json!({PHOTOS: []}))
        .await
        .expect("removed");
    let seen = world.rows("recycle_bin_removal", "seen_at").await;
    assert_eq!(seen.len(), 1);
    assert!(seen[0].starts_with("2027-01-06T09:00:00"), "{seen:?}");
}

/// The automations that ran for a photo that was refused say so.
#[tokio::test]
async fn the_failed_runs_of_a_refused_photo_are_kept() {
    let world = World::new().await;
    world
        .owner
        .create_automation(
            NOTE,
            from(json!({
                "name": "stamps", "trigger": "update", "timing": "before_save",
                "actions": [{"type": "update_record",
                    "values": [{"field": "custom:text", "formula": "'stamped'"}]}],
            })),
            context(),
        )
        .await
        .expect("automation");
    world
        .owner
        .create_validation_rule(
            NOTE,
            from(
                json!({"name": "none", "condition": "ISCHANGED(custom:pictures)",
                "message": "No"}),
            ),
            context(),
        )
        .await
        .expect("rule");
    let note = world.note().await;
    let mut save = world.prepared_photo(&note, "a joint").await;
    assert!(matches!(
        save.save(&world.files).await,
        Err(Unsaved::Refused(ObjectError::Validation(_)))
    ));
    let (runs, _) = world
        .owner
        .automation_runs(NOTE, "stamps", None, 50)
        .await
        .expect("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].outcome, RunOutcome::Failed);
    assert_eq!(runs[0].record, note.public_id);
}

/// A copy of a server's workspace takes the rest of an object that has
/// fields for files, and not those (ADR 0055 §11).
#[tokio::test]
async fn a_replica_leaves_out_the_fields_that_hold_files() {
    let world = World::new().await;
    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let remote =
        replica_definitions::RemoteObject::from_definition(&object, AccessFlags::FULL, None);
    assert!(remote.fields.iter().any(|field| field.api_name == PHOTOS));
    let directory = tempfile::tempdir().expect("dir");
    let databases = Arc::new(SqliteTenantDatabases::new(
        directory.path(),
        SQLITE_MIGRATIONS,
    ));
    let device = ObjectService::new(
        Arc::new(SqliteObjectStore::new(databases)),
        world.owner.caller().clone(),
    )
    .with_file_fields()
    .with_replica();
    for _ in 0..2 {
        device
            .apply_remote_definitions(std::slice::from_ref(&remote))
            .await
            .expect("definitions");
        let (held, _) = device.describe(NOTE).await.expect("object");
        assert!(held.field("custom:text").is_some());
        for field in [PHOTOS, SIGNATURE] {
            assert!(held.field(field).is_none(), "{field}");
        }
    }
}

/// A report lists what the member who runs it may read, whoever made it.
#[tokio::test]
async fn a_report_lists_files_only_for_who_may_read_the_field() {
    let world = World::new().await;
    let note = world.note().await;
    let photo = world.photo(&note, "a joint").await;
    world.sign(&note, "Ana", None).await;
    let maker = world.member(&[
        RECORDS_MODIFY_ALL_PERMISSION,
        OBJECTS_MANAGE_PERMISSION,
        REPORTS_MANAGE_PERMISSION,
    ]);
    let report = maker
        .create_report(
            from(json!({
                "name": "All of it", "visibility": "workspace",
                "query": format!("SELECT name, {PHOTOS}, {SIGNATURE} FROM {NOTE}"),
            })),
            context(),
        )
        .await
        .expect("report");
    let member = world.member(&[RECORDS_MODIFY_ALL_PERMISSION]);
    let (_, result) = member.run_report(report.id, None, None).await.expect("run");
    assert_eq!(ids(result.rows[0].get(PHOTOS)), [photo]);
    let told = serde_json::to_string(&result.rows).expect("rows");
    let keys = world.rows("record_files", "lower(hex(sealing_key))").await;
    assert!(keys.iter().all(|key| !told.to_lowercase().contains(key)));

    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let version = object.field(PHOTOS).expect("photos").version;
    world
        .owner
        .update_field(
            NOTE,
            PHOTOS,
            from(json!({"expected_version": version, "read_permission": "notes.pictures.read"})),
            context(),
        )
        .await
        .expect("hidden");
    let refused = member
        .run_report(report.id, None, None)
        .await
        .expect_err("a field that is not there");
    assert!(
        codes(&refused)
            .iter()
            .all(|code| code.starts_with("query.")),
        "{refused:?}"
    );
}

/// A workspace whose file already holds records, history and photos gets the
/// columns of this slice: what is there stays, and what it never said is
/// not made up.
#[tokio::test]
async fn an_upgrade_keeps_the_rows_that_are_there() {
    let mut world = World::new().await;
    let note = world.note().await;
    let (kept, gone) = (
        world.photo(&note, "a joint").await,
        world.photo(&note, "a tap").await,
    );
    world.sign(&note, "Ana", None).await;
    world
        .update(&note, json!({PHOTOS: [{"id": kept}]}))
        .await
        .expect("removed");
    let before = world.history(&note).await;
    {
        let pool = world.databases.pool(world.tenant).await.expect("pool");
        for sql in [
            "ALTER TABLE record_files DROP COLUMN reference",
            "ALTER TABLE record_history DROP COLUMN version",
            "ALTER TABLE record_activity DROP COLUMN unrecorded",
            "DROP TABLE refused_files",
            "DELETE FROM migration_ledger WHERE id LIKE '0082_%' OR id LIKE '0083_%' \
               OR id LIKE '0088_%'",
        ] {
            sqlx::query(sql).execute(&pool).await.expect(sql);
        }
    }
    world.databases.close_all().await;
    world.databases = Arc::new(SqliteTenantDatabases::new(
        world._directory.path(),
        SQLITE_MIGRATIONS,
    ));
    world.store = Arc::new(SqliteObjectStore::new(world.databases.clone()));
    world.files = RecordFiles::new(
        world.store.clone(),
        Arc::new(world.databases.files().clone()),
        world.tenant,
    );
    world.owner = ObjectService::new(world.store.clone(), world.owner.caller().clone())
        .with_own_recycle_bin(world.clock.clone())
        .with_file_fields();
    let mut after = world.history(&note).await;
    assert!(after.iter().all(|entry| entry.version.is_none()));
    for (entry, before) in after.iter_mut().zip(&before) {
        entry.version = before.version;
    }
    assert_eq!(after, before);
    assert_eq!(ids(world.read(&note).await.values.get(PHOTOS)), [kept]);
    for file in [kept, gone] {
        world
            .files
            .read(file, FileVariant::Original)
            .await
            .expect("still there");
    }
    assert!(world.removed(&note, PHOTOS).await.is_empty());
    let changes = world.changes(&world.owner, &note).await;
    assert_eq!((changes.fields.len(), changes.unrecorded), (0, true));
    // And it goes on as any other.
    world
        .update(&note, json!({PHOTOS: [], "custom:text": "x"}))
        .await
        .expect("saved");
    assert_eq!(world.removed(&note, PHOTOS).await.len(), 1);
    assert_eq!(world.changed(&note).await, [PHOTOS, "custom:text"]);
}

/// An image of the note's that could not be saved, `at` this many days.
async fn refused(world: &World, note: &Record, field: &str, at: i64) -> RefusedImage {
    world
        .owner
        .file_target(NOTE, &note.public_id, field)
        .await
        .expect("target")
        .refused(Uuid::now_v7(), day(at), "files.image_invalid")
}

async fn told(engine: &ObjectService, more: &[RefusedImage]) -> Vec<Uuid> {
    let told = engine.refused_files(more).await.expect("refused");
    told.iter().map(|one| one.id).collect()
}

/// Kept in the workspace's own file as ids, when and why, and nothing else;
/// told of until it is seen, a deleted record's too.
#[tokio::test]
async fn an_image_that_could_not_be_saved_is_told_of_until_it_is_seen() {
    let world = World::new().await;
    let note = world.note().await;
    let photo = refused(&world, &note, PHOTOS, 1).await;
    let mark = refused(&world, &note, SIGNATURE, 0).await;
    for one in [&photo, &mark, &photo] {
        world.files.keep_refusal(one).await.expect("kept");
    }
    let all = world.owner.refused_files(&[]).await.expect("refused");
    assert_eq!(all.len(), 2);
    assert_eq!(
        all[1],
        RefusedFile {
            id: photo.id,
            object: NOTE.into(),
            record: note.public_id.clone(),
            field: PHOTOS.into(),
            kind: FieldType::Photos,
            at: day(1),
            code: "files.image_invalid".into(),
        }
    );
    assert_eq!((all[0].id, all[0].kind), (mark.id, FieldType::Signature));
    let columns = world
        .rows("pragma_table_info('refused_files')", "name")
        .await;
    assert_eq!(
        columns,
        ["tenant_id", "id", "record_id", "field_id", "at", "code"]
    );

    let version = world.read(&note).await.version;
    world
        .owner
        .delete_record(NOTE, &note.public_id, version, context())
        .await
        .expect("deleted");
    assert_eq!(told(&world.owner, &[]).await, [mark.id, photo.id]);
    assert!(world
        .owner
        .refused_file_seen(photo.id, &[])
        .await
        .expect("seen"));
    assert_eq!(told(&world.owner, &[]).await, [mark.id]);

    // The purge takes the record's, and one that comes after it is not kept.
    let budget = std::time::Duration::from_secs(60);
    purge_recycle_bin(world.store.clone(), world.tenant, day(30), budget)
        .await
        .expect("purged");
    world.files.keep_refusal(&photo).await.expect("not kept");
    assert!(world.rows("refused_files", "id").await.is_empty());
    assert!(told(&world.owner, &[photo]).await.is_empty());
}

/// The page compares what it is told, so a refusal has one time from the
/// moment it is made: the finest the database keeps.
#[tokio::test]
async fn a_refused_image_has_the_same_time_before_and_after_it_is_kept() {
    let world = World::new().await;
    let note = world.note().await;
    let target = world
        .owner
        .file_target(NOTE, &note.public_id, PHOTOS)
        .await
        .expect("target");
    let at = day(0) + chrono::TimeDelta::nanoseconds(123_456_789);
    let one = target.refused(Uuid::now_v7(), at, "photos.failed");
    let more = [one.clone()];
    let before = world.owner.refused_files(&more).await.expect("refused");
    world.files.keep_refusal(&one).await.expect("kept");
    let after = world.owner.refused_files(&[]).await.expect("refused");
    assert_eq!(before.len(), 1);
    assert_eq!(before, after);
}

/// The last hundred, and no code longer than any there is.
#[tokio::test]
async fn only_so_many_refused_images_are_kept() {
    let world = World::new().await;
    let note = world.note().await;
    let first = refused(&world, &note, PHOTOS, 0).await;
    let mut all = Vec::new();
    for at in 0..=REFUSED_FILES_MAX as i64 {
        let one = RefusedImage {
            id: Uuid::now_v7(),
            at: day(at),
            code: "x".repeat(5_000),
            ..first.clone()
        };
        world.files.keep_refusal(&one).await.expect("kept");
        all.push(one.id);
    }
    assert_eq!(told(&world.owner, &[]).await, all[1..]);
    let codes = world.rows("refused_files", "code").await;
    assert!(codes.iter().all(|code| code.len() == 100));
}

/// Nobody hears of a record or a field they may not read, nor hides its
/// notice, whether the workspace has it yet or not.
#[tokio::test]
async fn a_refused_image_is_told_of_only_to_who_may_read_its_record_and_field() {
    let world = World::new().await;
    let note = world.note().await;
    let one = refused(&world, &note, PHOTOS, 0).await;
    let late = refused(&world, &note, PHOTOS, 1).await;
    world.files.keep_refusal(&one).await.expect("kept");
    let more = [late.clone(), one.clone()];
    assert_eq!(told(&world.owner, &more).await, [one.id, late.id]);
    let reader = world.member(&[RECORDS_MODIFY_ALL_PERMISSION]);
    assert_eq!(told(&reader, &more).await, [one.id, late.id]);
    let stranger = world.member(&[]);
    assert!(told(&stranger, &more).await.is_empty());

    let (object, _) = world.owner.describe(NOTE).await.expect("object");
    let version = object.field(PHOTOS).expect("field").version;
    let read = json!({"expected_version": version, "read_permission": "notes.held.read"});
    world
        .owner
        .update_field(NOTE, PHOTOS, from(read), context())
        .await
        .expect("read permission");
    for engine in [&reader, &stranger] {
        assert!(told(engine, &more).await.is_empty());
        for id in [one.id, late.id] {
            let seen = engine.refused_file_seen(id, &more).await.expect("answer");
            assert!(!seen);
        }
    }
    assert_eq!(world.rows("refused_files", "id").await.len(), 1);
}

/// A detail goes to the recycle bin with its master, and is still told of.
#[tokio::test]
async fn a_refused_image_of_a_detail_is_told_of_with_its_master_deleted() {
    let world = World::new().await;
    let note = world.note().await;
    let made = json!({"name": "part", "label": "Part", "plural_label": "Parts"});
    world
        .owner
        .create_object(from(made), context())
        .await
        .expect("object");
    for field in [
        json!({"name": "note", "label": "Note", "field_type": "master_detail",
            "reference_object": NOTE}),
        json!({"name": "pictures", "label": "Pictures", "field_type": "photos"}),
    ] {
        world
            .owner
            .create_field("custom:part", from(field), context())
            .await
            .expect("field");
    }
    let values = json!({"name": "A part", "custom:note": note.public_id});
    let part = world
        .owner
        .create_record("custom:part", &body(values), context())
        .await
        .expect("part");
    let one = world
        .owner
        .file_target("custom:part", &part.public_id, PHOTOS)
        .await
        .expect("target")
        .refused(Uuid::now_v7(), day(0), "photos.not_fetched");
    world.files.keep_refusal(&one).await.expect("kept");
    let version = world.read(&note).await.version;
    world
        .owner
        .delete_record(NOTE, &note.public_id, version, context())
        .await
        .expect("deleted");
    assert_eq!(told(&world.owner, &[]).await, [one.id]);
    let stranger = world.member(&[]);
    assert!(told(&stranger, &[]).await.is_empty());
}
