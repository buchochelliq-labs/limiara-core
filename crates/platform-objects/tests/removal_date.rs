//! When a workspace kept only on a device empties its recycle bins (ADR
//! 0055 §5): one stored date decides, set once the member was told, and a
//! jump of the clock sets it again. The clock is the test's own.

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use platform_objects::record_files::{AttachFile, Markers, RecordFile, RecordFiles};
use platform_objects::store::{SqliteObjectStore, SQLITE_MIGRATIONS};
use platform_objects::*;
use platform_storage::files::FileVariant;
use platform_storage::sqlite::SqliteTenantDatabases;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::future::Future as _;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const NOTE: &str = "custom:note";
const PLUGIN: &str = "example.tracker";
const TICKET: &str = "example.tracker:ticket";

struct TestClock(Mutex<DateTime<Utc>>);

impl WallClock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().expect("clock")
    }
}

struct World {
    _directory: tempfile::TempDir,
    store: Arc<dyn ObjectStore>,
    files: Arc<SqliteTenantDatabases>,
    tenant: Uuid,
    clock: Arc<TestClock>,
    owner: ObjectService,
}

fn context() -> MutationContext {
    MutationContext::new(Uuid::now_v7())
}

fn day(day: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 1, 9, 0, 0).unwrap() + TimeDelta::days(day)
}

fn object(name: &str, label: &str) -> CreateObject {
    serde_json::from_value(json!({
        "name": name, "label": label, "plural_label": format!("{label}s"),
    }))
    .expect("object")
}

impl World {
    /// A workspace with a note object, its clock at day 0.
    async fn new() -> Self {
        let directory = tempfile::tempdir().expect("dir");
        let files = Arc::new(SqliteTenantDatabases::new(
            directory.path(),
            SQLITE_MIGRATIONS,
        ));
        let store: Arc<dyn ObjectStore> = Arc::new(SqliteObjectStore::new(files.clone()));
        let tenant = Uuid::now_v7();
        let clock = Arc::new(TestClock(Mutex::new(day(0))));
        let owner = ObjectService::new(
            store.clone(),
            ObjectCaller::new(
                tenant,
                Uuid::now_v7(),
                [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                Vec::new(),
            ),
        )
        .with_own_recycle_bin(clock.clone());
        owner
            .create_object(object("note", "Note"), context())
            .await
            .expect("note");
        Self {
            _directory: directory,
            store,
            files,
            tenant,
            clock,
            owner,
        }
    }

    fn at(&self, time: DateTime<Utc>) {
        *self.clock.0.lock().expect("clock") = time;
    }

    /// Opens the workspace each day up to `last`, as a member who uses the
    /// app does, so the clock never jumps.
    async fn use_until(&self, last: i64) {
        let from = (self.clock.now() - day(0)).num_days();
        for next in from + 1..=last {
            self.at(day(next));
            self.owner.removal_status().await.expect("status");
        }
    }

    async fn add(&self, object: &str, body: Value) -> Record {
        self.owner
            .create_record(object, body.as_object().expect("body"), context())
            .await
            .expect("record")
    }

    async fn delete(&self, object: &str, record: &Record) -> Record {
        self.owner
            .delete_record(object, &record.public_id, record.version, context())
            .await
            .expect("delete")
    }

    async fn deleted_note(&self) -> Record {
        let note = self.add(NOTE, json!({"name": "Old"})).await;
        self.delete(NOTE, &note).await
    }

    async fn told(&self, bins: &[&str], dismissed: bool) -> RemovalStatus {
        self.told_files(bins, &[], dismissed).await
    }

    /// Told of files as well.
    async fn told_files(&self, bins: &[&str], files: &[&str], dismissed: bool) -> RemovalStatus {
        let names = |names: &[&str]| -> Vec<String> {
            names.iter().map(|name| (*name).to_owned()).collect()
        };
        self.owner
            .removal_told(&names(bins), &names(files), dismissed)
            .await
            .expect("told")
    }

    async fn status(&self) -> RemovalStatus {
        self.owner.removal_status().await.expect("status")
    }

    /// The app's purge, as the platform.
    async fn purge(&self) -> OwnPurge {
        ObjectService::new(self.store.clone(), ObjectCaller::system(self.tenant))
            .with_own_recycle_bin(self.clock.clone())
            .purge_own_batch(&mut PurgeRun::new())
            .await
            .expect("purge")
    }

    async fn holds(&self, record: &Record) -> bool {
        let pool = self.files.pool(self.tenant).await.expect("pool");
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM records WHERE id = ?1")
            .bind(record.id.to_string())
            .fetch_one(&pool)
            .await
            .expect("count")
            > 0
    }

    async fn install_plugin(&self) -> ObjectService {
        let manifest = Manifest::parse_toml(include_str!(
            "../../../fixtures/plugins/tracker/plugin.toml"
        ))
        .expect("manifest");
        let installer = ObjectService::new(
            self.store.clone(),
            ObjectCaller::plugin_installer(self.tenant, Uuid::now_v7(), PLUGIN),
        );
        installer
            .install_plugin_objects(&manifest, context())
            .await
            .expect("install");
        installer
            .resume_plugin_objects(PLUGIN, context())
            .await
            .expect("on");
        installer
    }
}

fn purged(records: u64) -> OwnPurge {
    OwnPurge::Ran {
        purged: records,
        files: 0,
        more: false,
    }
}

#[tokio::test]
async fn nothing_is_purged_without_a_date_however_long_a_record_waits() {
    let world = World::new().await;
    let note = world.deleted_note().await;
    world.use_until(60).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert!(world.holds(&note).await);
    let status = world.status().await;
    assert!(!status.set && status.notice, "{status:?}");
    assert_eq!(status.removes_from, day(60 + 22));
    assert_eq!(
        status.bins,
        [RemovalBin {
            object: NOTE.into(),
            plural_label: "Notes".into(),
            records: 1,
            restorable: true,
        }]
    );
}

#[tokio::test]
async fn the_date_is_22_days_after_the_notice_and_purges_from_then() {
    let world = World::new().await;
    let old = world.deleted_note().await;
    world.use_until(30).await;
    let status = world.told(&[NOTE], false).await;
    assert!(status.set && status.notice, "{status:?}");
    assert_eq!(status.removes_from, day(52));

    // Deleted later: not on the notice, and 15 days in the bin after it.
    world.use_until(40).await;
    let recent = world.deleted_note().await;
    assert_eq!(world.status().await.bins[0].records, 1);

    world.use_until(51).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    world.at(day(52) - TimeDelta::microseconds(1));
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert!(world.holds(&old).await);

    world.at(day(52));
    assert_eq!(world.purge().await, purged(1));
    assert!(!world.holds(&old).await);
    assert!(world.holds(&recent).await);
    world.use_until(54).await;
    assert_eq!(world.purge().await, purged(0));
    world.use_until(56).await;
    assert_eq!(world.purge().await, purged(1));
    assert!(!world.holds(&recent).await);
    // Nothing to name any more.
    assert!(!world.status().await.notice);
}

#[tokio::test]
async fn telling_again_keeps_the_date_and_dismissing_closes_the_notice() {
    let world = World::new().await;
    world.deleted_note().await;
    world.told(&[NOTE], false).await;
    world.use_until(3).await;
    let again = world.told(&[NOTE], false).await;
    assert_eq!(again.removes_from, day(22));
    assert!(again.notice, "it stays until dismissed");
    let closed = world.told(&[NOTE], true).await;
    assert!(!closed.notice && closed.set, "{closed:?}");
    world.use_until(4).await;
    assert!(!world.status().await.notice);
}

#[tokio::test]
async fn a_bin_the_notice_did_not_name_leaves_no_date() {
    let world = World::new().await;
    world.deleted_note().await;
    for (bins, dismissed) in [(&[][..], false), (&["custom:other"][..], true)] {
        let status = world.told(bins, dismissed).await;
        assert!(!status.set && status.notice, "{status:?}");
    }
    world.use_until(40).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
}

#[tokio::test]
async fn empty_bins_set_the_date_with_no_notice() {
    let world = World::new().await;
    let status = world.told(&[], false).await;
    assert!(status.set && !status.notice, "{status:?}");
    assert_eq!(status.removes_from, day(22));
    // What is deleted now follows the ordinary 15 days, with no notice.
    world.deleted_note().await;
    assert!(!world.status().await.notice);
}

#[tokio::test]
async fn a_large_jump_either_way_sets_the_date_again() {
    // Ahead by more than 7 days, seen by the purge itself.
    let world = World::new().await;
    let note = world.deleted_note().await;
    world.told(&[NOTE], false).await;
    world.at(day(400));
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert_eq!(world.status().await.removes_from, day(422));
    // Corrected: that is a move back, so set again from the right time.
    world.at(day(1));
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert_eq!(world.status().await.removes_from, day(23));
    world.use_until(22).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert!(world.holds(&note).await);
    world.use_until(23).await;
    assert_eq!(world.purge().await, purged(1));
}

#[tokio::test]
async fn moves_of_7_days_forward_or_an_hour_back_keep_the_date() {
    let world = World::new().await;
    world.deleted_note().await;
    world.told(&[NOTE], false).await;
    world.at(day(7));
    assert_eq!(world.status().await.removes_from, day(22));
    world.at(day(14) + TimeDelta::microseconds(1));
    let jumped = world.status().await;
    assert_eq!(
        jumped.removes_from,
        day(36) + TimeDelta::microseconds(1),
        "one microsecond more than 7 days"
    );
    // An hour back is the clock being corrected; more is a jump.
    let seen = day(14) + TimeDelta::microseconds(1);
    world.at(seen - TimeDelta::hours(1));
    assert_eq!(world.status().await.removes_from, jumped.removes_from);
    let back = seen - TimeDelta::hours(1) - TimeDelta::microseconds(1);
    world.at(back);
    assert_eq!(
        world.status().await.removes_from,
        back + TimeDelta::days(22)
    );
}

/// A phone corrects its clock by a second or so now and then.
#[tokio::test]
async fn small_corrections_of_the_clock_never_put_the_purge_off() {
    let world = World::new().await;
    let note = world.deleted_note().await;
    world.told(&[NOTE], false).await;
    for next in 1..=22 {
        world.at(day(next));
        assert_eq!(world.status().await.removes_from, day(22));
        world.at(day(next) - TimeDelta::seconds(2));
        world.told(&[NOTE], false).await;
        assert_eq!(world.status().await.removes_from, day(22));
    }
    world.at(day(22) - TimeDelta::seconds(2));
    assert_eq!(world.purge().await, OwnPurge::Held);
    world.at(day(22));
    assert_eq!(world.purge().await, purged(1));
    assert!(!world.holds(&note).await);
}

/// The steps do not add up: the latest time seen stays where it was, so
/// together they are a jump once they pass an hour.
#[tokio::test]
async fn many_small_steps_back_are_a_jump_once_they_pass_an_hour() {
    let world = World::new().await;
    world.told(&[], false).await;
    for minutes in [20, 40, 60] {
        world.at(day(0) - TimeDelta::minutes(minutes));
        assert_eq!(world.status().await.removes_from, day(22));
    }
    let past = day(0) - TimeDelta::minutes(80);
    world.at(past);
    assert_eq!(
        world.status().await.removes_from,
        past + TimeDelta::days(22)
    );
}

/// The most an unnoticed clock can take: the date counts from the latest
/// time seen, so the notice always leaves 15 days; a record deleted during
/// a step back is kept 15 days less that step.
#[tokio::test]
async fn a_step_back_takes_no_more_than_itself() {
    let world = World::new().await;
    let old = world.deleted_note().await;
    world.at(day(0) - TimeDelta::hours(1));
    let status = world.told(&[NOTE], false).await;
    assert_eq!(status.removes_from, day(22), "from the latest time seen");
    world.use_until(30).await;
    assert_eq!(world.purge().await, purged(1));
    assert!(!world.holds(&old).await);

    world.at(day(30) - TimeDelta::hours(1));
    let note = world.deleted_note().await;
    assert_eq!(note.deleted_at, Some(day(30) - TimeDelta::hours(1)));
    // Corrected: this is the true time again.
    world.at(day(30));
    world.use_until(44).await;
    world.at(day(45) - TimeDelta::hours(1));
    assert_eq!(world.purge().await, purged(0));
    assert!(world.holds(&note).await);
    world.at(day(45) - TimeDelta::hours(1) + TimeDelta::microseconds(1));
    assert_eq!(world.purge().await, purged(1));
}

#[tokio::test]
async fn a_jump_without_a_date_does_not_make_one() {
    let world = World::new().await;
    world.deleted_note().await;
    world.status().await;
    for time in [day(300), day(2)] {
        world.at(time);
        assert_eq!(world.purge().await, OwnPurge::Held);
        assert!(!world.status().await.set);
    }
}

#[tokio::test]
async fn a_delete_while_the_clock_is_behind_waits_22_days_once_it_is_right() {
    let world = World::new().await;
    world.told(&[], false).await;
    world.use_until(30).await;
    // The clock falls back 28 days; the only thing to look at it is the
    // delete, which takes its time from it.
    world.at(day(2));
    let note = world.deleted_note().await;
    assert_eq!(note.deleted_at, Some(day(2)));
    // Corrected. Without the delete's own check this looks like no jump.
    world.at(day(31));
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert!(world.holds(&note).await);
    assert_eq!(world.status().await.removes_from, day(53));
    world.use_until(52).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    world.use_until(53).await;
    assert_eq!(world.purge().await, purged(1));
}

#[tokio::test]
async fn details_deleted_with_their_master_note_the_clock_and_go_with_it() {
    let world = World::new().await;
    world
        .owner
        .create_object(object("line", "Line"), context())
        .await
        .expect("line");
    world
        .owner
        .create_field(
            "custom:line",
            serde_json::from_value(json!({
                "name": "note", "label": "Note", "field_type": "master_detail",
                "reference_object": NOTE,
            }))
            .expect("field"),
            context(),
        )
        .await
        .expect("master-detail");
    let note = world.add(NOTE, json!({"name": "Master"})).await;
    let line = world
        .add(
            "custom:line",
            json!({"name": "Detail", "custom:note": note.public_id}),
        )
        .await;
    world.delete(NOTE, &note).await;
    let status = world.told(&["custom:line", NOTE], false).await;
    assert!(status.set && status.bins.len() == 2, "{status:?}");
    world.use_until(22).await;
    assert_eq!(world.purge().await, purged(2));
    assert!(!world.holds(&note).await && !world.holds(&line).await);
}

#[tokio::test]
async fn a_turned_off_plugin_is_passed_over_and_turning_it_on_clears_the_date() {
    let world = World::new().await;
    let installer = world.install_plugin().await;
    // A ticket is a detail of a project the workspace made.
    world
        .owner
        .create_object(object("project", "Project"), context())
        .await
        .expect("project");
    world
        .owner
        .create_field(
            TICKET,
            serde_json::from_value(json!({
                "name": "project", "label": "Project", "field_type": "master_detail",
                "reference_object": "custom:project",
            }))
            .expect("field"),
            context(),
        )
        .await
        .expect("master-detail");
    let project = world.add("custom:project", json!({"name": "Roof"})).await;
    let ticket = world
        .add(
            TICKET,
            json!({"name": "Slates", "custom:project": project.public_id}),
        )
        .await;
    world.delete("custom:project", &project).await;
    let note = world.deleted_note().await;

    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");
    // Neither its records nor the master they are details of are counted.
    let status = world.told(&[NOTE], false).await;
    assert!(status.set, "{status:?}");
    assert_eq!(status.bins.len(), 1, "{status:?}");
    world.use_until(22).await;
    assert_eq!(world.purge().await, purged(1));
    assert!(!world.holds(&note).await);
    assert!(world.holds(&project).await && world.holds(&ticket).await);

    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("on");
    let status = world.status().await;
    assert!(!status.set && status.notice, "{status:?}");
    assert_eq!(status.bins.len(), 2, "{status:?}");
    assert_eq!(world.purge().await, OwnPurge::Held);

    // Told of them, they go; a plugin that was on already changes nothing.
    let status = world.told(&[TICKET, "custom:project"], false).await;
    assert!(status.set, "{status:?}");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("still on");
    assert!(world.status().await.set);
    world.use_until(44).await;
    assert_eq!(world.purge().await, purged(2));
    assert!(!world.holds(&project).await && !world.holds(&ticket).await);
}

#[tokio::test]
async fn a_purge_that_fails_part_way_leaves_every_record() {
    let world = World::new().await;
    let notes = [world.deleted_note().await, world.deleted_note().await];
    world.told(&[NOTE], false).await;
    world.use_until(22).await;
    let pool = world.files.pool(world.tenant).await.expect("pool");
    sqlx::query(
        "CREATE TRIGGER crash BEFORE INSERT ON audit_log \
         BEGIN SELECT RAISE(ABORT, 'the phone died'); END",
    )
    .execute(&pool)
    .await
    .expect("trigger");
    let system = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant))
        .with_own_recycle_bin(world.clock.clone());
    assert!(system.purge_own_batch(&mut PurgeRun::new()).await.is_err());
    for note in &notes {
        assert!(world.holds(note).await);
    }
    sqlx::query("DROP TRIGGER crash")
        .execute(&pool)
        .await
        .expect("drop");
    assert_eq!(world.purge().await, purged(2));
}

#[tokio::test]
async fn a_date_that_cannot_be_read_purges_nothing() {
    let world = World::new().await;
    let note = world.deleted_note().await;
    world.told(&[NOTE], false).await;
    let pool = world.files.pool(world.tenant).await.expect("pool");
    sqlx::query("UPDATE recycle_bin_removal SET removes_from = 'soon'")
        .execute(&pool)
        .await
        .expect("spoil");
    world.at(day(23));
    let system = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant))
        .with_own_recycle_bin(world.clock.clone());
    assert!(system.purge_own_batch(&mut PurgeRun::new()).await.is_err());
    assert!(world.holds(&note).await);
}

#[tokio::test]
async fn an_engine_that_is_not_a_local_workspaces_keeps_no_date_and_purges_nothing() {
    let world = World::new().await;
    let note = world.deleted_note().await;
    world.told(&[NOTE], false).await;
    world.use_until(22).await;
    let system = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant));
    let replica = system
        .clone()
        .with_own_recycle_bin(world.clock.clone())
        .with_replica();
    for engine in [system, replica] {
        assert!(matches!(
            engine.purge_own_batch(&mut PurgeRun::new()).await,
            Err(ObjectError::PermissionDenied)
        ));
        assert!(engine.removal_status().await.is_err());
        assert!(engine.removal_told(&[], &[], false).await.is_err());
    }
    assert!(world.holds(&note).await);
}

/// A detail comes back only with its master, so while a turned-off plugin
/// hides the master the notice does not count it.
#[tokio::test]
async fn details_of_a_turned_off_plugins_records_are_not_counted_or_purged() {
    let world = World::new().await;
    let installer = world.install_plugin().await;
    world
        .owner
        .create_field(
            NOTE,
            serde_json::from_value(json!({
                "name": "ticket", "label": "Ticket", "field_type": "master_detail",
                "reference_object": TICKET,
            }))
            .expect("field"),
            context(),
        )
        .await
        .expect("master-detail");
    let ticket = world.add(TICKET, json!({"name": "Slates"})).await;
    let note = world
        .add(
            NOTE,
            json!({"name": "Detail", "custom:ticket": ticket.public_id}),
        )
        .await;
    world.delete(TICKET, &ticket).await;
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");
    let status = world.told(&[], false).await;
    assert!(status.set && status.bins.is_empty(), "{status:?}");
    world.use_until(22).await;
    assert_eq!(world.purge().await, purged(0));
    assert!(world.holds(&note).await);
}

/// A deleted object cannot be brought back, nor can its records, so they go
/// with the rest. The notice still says so.
#[tokio::test]
async fn the_bin_of_a_deleted_object_is_named_and_cannot_be_opened() {
    let world = World::new().await;
    world.deleted_note().await;
    let object = world.owner.describe(NOTE).await.expect("note").0;
    world
        .owner
        .delete_object(NOTE, object.version, context())
        .await
        .expect("delete object");
    let status = world.told(&[], false).await;
    assert!(!status.set && status.notice, "{status:?}");
    assert_eq!(
        status.bins,
        [RemovalBin {
            object: NOTE.into(),
            plural_label: "Notes".into(),
            records: 1,
            restorable: false,
        }]
    );
    assert!(world.told(&[NOTE], false).await.set);
    world.use_until(22).await;
    assert_eq!(world.purge().await, purged(1));
}

/// What a run leaves alone is read once, before its first batch; each batch
/// asks again about what it is about to remove.
#[tokio::test]
async fn a_plugin_turned_off_during_a_run_keeps_its_records_and_those_tied_to_them() {
    let world = World::new().await;
    let installer = world.install_plugin().await;
    world
        .owner
        .create_field(
            NOTE,
            serde_json::from_value(json!({
                "name": "ticket", "label": "Ticket", "field_type": "master_detail",
                "reference_object": TICKET,
            }))
            .expect("field"),
            context(),
        )
        .await
        .expect("master-detail");
    world
        .owner
        .create_object(object("task", "Task"), context())
        .await
        .expect("task");
    // The first batch takes these.
    for _ in 0..platform_objects::recycle_bin::PURGE_BATCH {
        let task = world.add("custom:task", json!({"name": "Task"})).await;
        world.delete("custom:task", &task).await;
    }
    world.at(day(0) + TimeDelta::minutes(1));
    let ticket = world.add(TICKET, json!({"name": "Slates"})).await;
    let note = world
        .add(
            NOTE,
            json!({"name": "Detail", "custom:ticket": ticket.public_id}),
        )
        .await;
    world.delete(TICKET, &ticket).await;
    let task = world.add("custom:task", json!({"name": "Last"})).await;
    world.delete("custom:task", &task).await;
    world.told(&[NOTE, TICKET, "custom:task"], false).await;
    world.use_until(23).await;

    let app = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant))
        .with_own_recycle_bin(world.clock.clone());
    let mut run = PurgeRun::new();
    assert_eq!(
        app.purge_own_batch(&mut run).await.expect("first"),
        OwnPurge::Ran {
            purged: 100,
            files: 0,
            more: true
        }
    );
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");
    assert_eq!(
        app.purge_own_batch(&mut run).await.expect("second"),
        purged(1),
        "only the last task"
    );
    assert!(world.holds(&ticket).await && world.holds(&note).await);
}

struct NoReference;

#[async_trait]
impl AttachFile for NoReference {
    async fn attach(&mut self, _: &mut dyn ObjectTx, _: &RecordFile) -> Result<(), ObjectError> {
        Ok(())
    }
}

/// Sealed files, which no field holds yet: any field stands for one.
impl World {
    async fn held_field(&self) -> FieldDefinition {
        let field = json!({"name": "held", "label": "Held", "field_type": "text"});
        let field = serde_json::from_value(field).expect("field");
        self.owner
            .create_field(NOTE, field, context())
            .await
            .expect("field")
    }

    fn sealed(&self) -> RecordFiles {
        let files = Arc::new(self.files.files().clone());
        RecordFiles::new(self.store.clone(), files, self.tenant)
    }

    /// A file with its preview.
    async fn file(&self, record: &Record, field: Uuid) -> Uuid {
        let sealed = self.sealed();
        let (original, preview) = (b"content".to_vec(), b"small".to_vec());
        let mut pending = sealed
            .prepare(record.id, field, original, Some(preview))
            .expect("prepared");
        sealed
            .save(&mut pending, &mut NoReference)
            .await
            .expect("saved")
            .id
    }

    /// A file the record stopped holding just now.
    async fn removed_file(&self, record: &Record, field: Uuid) -> Uuid {
        let id = self.file(record, field).await;
        let mut tx = self.store.begin(self.tenant).await.expect("tx");
        let now = self.clock.now();
        assert!(tx.set_file_removed(id, Some(now)).await.expect("removed"));
        tx.commit().await.expect("commit");
        id
    }

    /// Whether the file and its preview are there and open; `false` only
    /// when neither has a key or anything on disk.
    async fn keeps(&self, id: Uuid) -> bool {
        let folder = self.files.files().folder_for(self.tenant);
        let mut kept = Vec::new();
        for (variant, name) in [
            (FileVariant::Original, id.to_string()),
            (FileVariant::Preview, format!("{id}.preview")),
        ] {
            kept.push(self.sealed().read(id, variant).await.is_ok());
            kept.push(folder.join(name).exists());
        }
        assert!(kept.iter().all(|one| *one == kept[0]), "{id}: {kept:?}");
        kept[0]
    }
}

#[tokio::test]
async fn files_go_with_the_records_and_removals_only_once_the_date_comes() {
    let world = World::new().await;
    let held = world.held_field().await;
    let dropped = world
        .owner
        .create_field(
            NOTE,
            serde_json::from_value(json!({"name": "old", "label": "Old", "field_type": "text"}))
                .expect("field"),
            context(),
        )
        .await
        .expect("field");
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let binned = world.add(NOTE, json!({"name": "Old"})).await;
    let stays = world.file(&live, held.id).await;
    let going = [
        world.file(&binned, held.id).await,
        world.removed_file(&live, held.id).await,
        world.file(&live, dropped.id).await,
    ];
    world.delete(NOTE, &binned).await;
    world
        .owner
        .delete_field(NOTE, &dropped.api_name, dropped.version, context())
        .await
        .expect("field deleted");

    // No date, and then one that has not come: nothing goes, however old.
    world.use_until(40).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    world.told_files(&[NOTE], &[NOTE], false).await;
    world.use_until(61).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    for id in going {
        assert!(world.keeps(id).await);
    }

    world.use_until(62).await;
    // Removed today, so it stays its 15 days.
    let recent = world.removed_file(&live, held.id).await;
    // The one that went with its record counts as well.
    let gone = OwnPurge::Ran {
        purged: 1,
        files: 3,
        more: false,
    };
    assert_eq!(world.purge().await, gone);
    for id in going {
        assert!(!world.keeps(id).await);
    }
    assert!(world.keeps(stays).await && world.keeps(recent).await);
    world.use_until(76).await;
    assert_eq!(world.purge().await, purged(0));
    assert!(world.keeps(recent).await);
    // To the day after the 15th: a file goes once it is past them.
    world.use_until(78).await;
    let last = OwnPurge::Ran {
        purged: 0,
        files: 1,
        more: false,
    };
    assert_eq!(world.purge().await, last);
    assert!(!world.keeps(recent).await && world.keeps(stays).await);
}

#[tokio::test]
async fn removed_files_go_in_batches_until_none_is_due() {
    let world = World::new().await;
    let held = world.held_field().await;
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let first = world.removed_file(&live, held.id).await;
    let mut tx = world.store.begin(world.tenant).await.expect("tx");
    let row = tx.record_file(first).await.expect("row").expect("a row");
    for _ in 0..REMOVED_FILES_BATCH {
        let id = Uuid::now_v7();
        let another = RecordFile { id, ..row.clone() };
        tx.add_record_file(&another).await.expect("added");
        let now = world.clock.now();
        assert!(tx.set_file_removed(id, Some(now)).await.expect("removed"));
    }
    tx.commit().await.expect("commit");
    world.told_files(&[], &[NOTE], false).await;
    world.use_until(22).await;
    let app = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant))
        .with_own_recycle_bin(world.clock.clone());
    let mut run = PurgeRun::new();
    for (files, more) in [(REMOVED_FILES_BATCH.into(), true), (1, false), (0, false)] {
        let ran = OwnPurge::Ran {
            purged: 0,
            files,
            more,
        };
        assert_eq!(app.purge_own_batch(&mut run).await.expect("batch"), ran);
    }
}

/// The records and the removed files go together or not at all.
#[tokio::test]
async fn a_purge_that_cannot_erase_removed_files_keeps_everything() {
    let world = World::new().await;
    let held = world.held_field().await;
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let binned = world.add(NOTE, json!({"name": "Old"})).await;
    let files = [
        world.file(&binned, held.id).await,
        world.removed_file(&live, held.id).await,
    ];
    world.delete(NOTE, &binned).await;
    world.told_files(&[NOTE], &[NOTE], false).await;
    world.use_until(22).await;
    let pool = world.files.pool(world.tenant).await.expect("pool");
    sqlx::query(
        "CREATE TRIGGER crash BEFORE UPDATE ON record_files WHEN OLD.removed_at IS NOT NULL \
         BEGIN SELECT RAISE(ABORT, 'the phone died'); END",
    )
    .execute(&pool)
    .await
    .expect("trigger");
    let app = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant))
        .with_own_recycle_bin(world.clock.clone());
    assert!(app.purge_own_batch(&mut PurgeRun::new()).await.is_err());
    assert!(world.holds(&binned).await);
    for id in files {
        assert!(world.keeps(id).await);
    }
}

/// A purge given up at any moment leaves each record with its file or
/// neither, and the sweep takes what a crash left on disk.
#[tokio::test]
async fn a_purge_cut_short_at_any_moment_loses_and_orphans_nothing() {
    let world = World::new().await;
    let held = world.held_field().await;
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let binned = world.add(NOTE, json!({"name": "Old"})).await;
    let files = [
        world.file(&binned, held.id).await,
        world.removed_file(&live, held.id).await,
    ];
    let stays = world.file(&live, held.id).await;
    world.delete(NOTE, &binned).await;
    world.told_files(&[NOTE], &[NOTE], false).await;
    world.use_until(22).await;
    let folder = world.files.files().folder_for(world.tenant);
    let sealed = std::fs::read(folder.join(files[0].to_string())).expect("sealed");

    let app = ObjectService::new(world.store.clone(), ObjectCaller::system(world.tenant))
        .with_own_recycle_bin(world.clock.clone());
    let mut cuts = 0;
    while world.holds(&binned).await {
        for id in files {
            assert!(world.keeps(id).await, "lost after {cuts} steps");
        }
        cuts += 1;
        let mut run = PurgeRun::new();
        let mut purge = Box::pin(app.purge_own_batch(&mut run));
        let mut left = cuts;
        std::future::poll_fn(|cx| match left {
            0 => std::task::Poll::Ready(()),
            _ => {
                left -= 1;
                purge.as_mut().poll(cx).map(|done| {
                    done.expect("purged");
                })
            }
        })
        .await;
        drop(purge);
        // Whoever cut it short knows when it may have gone all the same.
        if !world.holds(&binned).await {
            assert!(run.may_have_removed());
        } else if cuts == 1 {
            assert!(!run.may_have_removed());
        }
    }
    assert!(cuts > 10, "cut only {cuts} times");
    // As if the phone had died between the commit and the deletes.
    std::fs::write(folder.join(files[0].to_string()), sealed).expect("left");
    world.sealed().sweep(Markers::Keep).await.expect("sweep");
    for id in files {
        assert!(!world.keeps(id).await);
    }
    assert!(world.keeps(stays).await);
}

/// As a delete of a record does: what a field or an object held is counted
/// from a time the clock gave.
#[tokio::test]
async fn deleting_a_field_or_an_object_while_the_clock_is_behind_sets_the_date_again() {
    for whole_object in [false, true] {
        let world = World::new().await;
        let held = world.held_field().await;
        let live = world.add(NOTE, json!({"name": "Live"})).await;
        let file = world.file(&live, held.id).await;
        world.told(&[], false).await;
        world.use_until(30).await;
        world.at(day(2));
        if whole_object {
            let (object, _) = world.owner.describe(NOTE).await.expect("object");
            let deleted = world.owner.delete_object(NOTE, object.version, context());
            assert_eq!(deleted.await.expect("deleted").updated_at, day(2));
        } else {
            let deleted = world
                .owner
                .delete_field(NOTE, &held.api_name, held.version, context());
            assert_eq!(deleted.await.expect("deleted").updated_at, day(2));
        }
        world.at(day(31));
        assert_eq!(world.purge().await, OwnPurge::Held);
        assert!(world.keeps(file).await);
        assert_eq!(world.status().await.removes_from, day(53));
        world.use_until(53).await;
        let gone = OwnPurge::Ran {
            purged: 0,
            files: 1,
            more: false,
        };
        assert_eq!(world.purge().await, gone);
        assert!(!world.keeps(file).await);
    }
}

fn waiting(object: &str, plural_label: &str, files: i64) -> RemovalFiles {
    RemovalFiles {
        object: object.into(),
        plural_label: plural_label.into(),
        files,
    }
}

/// The member is told of files that wait to be erased as of records, and no
/// date is set by a notice that did not name them (ADR 0055 §5).
#[tokio::test]
async fn files_waiting_to_be_erased_are_named_before_a_date_is_set() {
    let world = World::new().await;
    let held = world.held_field().await;
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let binned = world.add(NOTE, json!({"name": "Old"})).await;
    let stays = world.file(&live, held.id).await;
    // It goes with its record, whose bin the notice names.
    world.file(&binned, held.id).await;
    // Restoring that record would not keep this one.
    let of_binned = world.removed_file(&binned, held.id).await;
    let removed = world.removed_file(&live, held.id).await;
    world.delete(NOTE, &binned).await;

    let status = world.status().await;
    assert!(!status.set && status.notice, "{status:?}");
    assert_eq!(status.files, [waiting(NOTE, "Notes", 2)]);
    // A page that names only the bin, however often, sets no date.
    let status = world.told(&[NOTE], true).await;
    assert!(!status.set && status.notice, "{status:?}");
    world.use_until(40).await;
    assert_eq!(world.purge().await, OwnPurge::Held);
    assert!(world.keeps(removed).await && world.keeps(of_binned).await);

    let status = world.told_files(&[NOTE], &[NOTE], false).await;
    assert!(status.set && status.notice, "{status:?}");
    assert_eq!(status.removes_from, day(62));
    assert_eq!(status.files, [waiting(NOTE, "Notes", 2)]);
    world.use_until(62).await;
    // Removed today, so it does not go when the date comes.
    world.removed_file(&live, held.id).await;
    assert_eq!(world.status().await.files, [waiting(NOTE, "Notes", 2)]);
    world.purge().await;
    assert!(!world.keeps(removed).await && !world.keeps(of_binned).await);
    assert!(world.keeps(stays).await);
    let status = world.status().await;
    assert!(status.set && !status.notice, "{status:?}");
    assert_eq!(status.files, []);
}

/// With nothing in the bins, files alone are a notice of their own, and
/// those of a deleted field or a deleted object count too.
#[tokio::test]
async fn files_of_deleted_fields_and_objects_are_named_with_empty_bins() {
    for whole_object in [false, true] {
        let world = World::new().await;
        let held = world.held_field().await;
        let live = world.add(NOTE, json!({"name": "Live"})).await;
        let file = world.file(&live, held.id).await;
        assert!(!world.status().await.notice);
        if whole_object {
            let (object, _) = world.owner.describe(NOTE).await.expect("object");
            let deleted = world.owner.delete_object(NOTE, object.version, context());
            deleted.await.expect("deleted");
        } else {
            let deleted = world
                .owner
                .delete_field(NOTE, &held.api_name, held.version, context());
            deleted.await.expect("deleted");
        }
        let status = world.told(&[], false).await;
        assert!(!status.set && status.notice, "{status:?}");
        assert!(status.bins.is_empty(), "{status:?}");
        assert_eq!(status.files, [waiting(NOTE, "Notes", 1)]);
        // Told, it stays until the member dismisses it.
        let status = world.told_files(&[], &[NOTE], false).await;
        assert!(status.set && status.notice, "{status:?}");
        assert!(world.status().await.notice);
        let status = world.told_files(&[], &[NOTE], true).await;
        assert!(status.set && !status.notice, "{status:?}");
        world.use_until(22).await;
        world.purge().await;
        assert!(!world.keeps(file).await);
    }
}

/// A record the bin holds for a turned-off plugin keeps all its files: those
/// it stopped holding, and those of a field deleted since. The notice does
/// not name them until the plugin is on again.
#[tokio::test]
async fn files_of_a_record_held_for_a_turned_off_plugin_are_kept_and_not_named() {
    let world = World::new().await;
    let held = world.held_field().await;
    let dropped = json!({"name": "old", "label": "Old", "field_type": "text"});
    let dropped = world
        .owner
        .create_field(
            NOTE,
            serde_json::from_value(dropped).expect("field"),
            context(),
        )
        .await
        .expect("field");
    let installer = world.install_plugin().await;
    world
        .owner
        .create_field(
            TICKET,
            serde_json::from_value(json!({
                "name": "note", "label": "Note", "field_type": "master_detail",
                "reference_object": NOTE,
            }))
            .expect("field"),
            context(),
        )
        .await
        .expect("master-detail");
    let note = world.add(NOTE, json!({"name": "Roof"})).await;
    world
        .add(
            TICKET,
            json!({"name": "Slates", "custom:note": note.public_id}),
        )
        .await;
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let kept = [
        world.file(&note, held.id).await,
        world.removed_file(&note, held.id).await,
        world.file(&note, dropped.id).await,
    ];
    let going = world.removed_file(&live, held.id).await;
    world.delete(NOTE, &note).await;
    world
        .owner
        .delete_field(NOTE, &dropped.api_name, dropped.version, context())
        .await
        .expect("field deleted");
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("off");

    let status = world.told_files(&[], &[NOTE], false).await;
    assert!(status.set && status.bins.is_empty(), "{status:?}");
    world.use_until(22).await;
    let one = OwnPurge::Ran {
        purged: 0,
        files: 1,
        more: false,
    };
    assert_eq!(world.purge().await, one);
    assert!(!world.keeps(going).await);
    for id in kept {
        assert!(world.keeps(id).await);
    }
    assert_eq!(status.files, [waiting(NOTE, "Notes", 1)]);

    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("on");
    let status = world.status().await;
    assert!(!status.set && status.notice, "{status:?}");
    assert_eq!(status.files, [waiting(NOTE, "Notes", 2)]);
    world.told_files(&[NOTE, TICKET], &[NOTE], false).await;
    world.use_until(44).await;
    let all = OwnPurge::Ran {
        purged: 2,
        files: 3,
        more: false,
    };
    assert_eq!(world.purge().await, all);
}

/// What a question before deleting a field or an object has to say.
#[tokio::test]
async fn files_that_would_go_with_a_field_or_an_object_are_counted() {
    let world = World::new().await;
    let held = world.held_field().await;
    let other = json!({"name": "other", "label": "Other", "field_type": "text"});
    let other = world
        .owner
        .create_field(
            NOTE,
            serde_json::from_value(other).expect("field"),
            context(),
        )
        .await
        .expect("field");
    let live = world.add(NOTE, json!({"name": "Live"})).await;
    let binned = world.add(NOTE, json!({"name": "Old"})).await;
    world.file(&live, held.id).await;
    world.removed_file(&live, held.id).await;
    world.file(&binned, held.id).await;
    world.file(&live, other.id).await;
    world.delete(NOTE, &binned).await;
    let count = |field: Option<&'static str>| world.owner.files_going_with(NOTE, field);
    // The removed one waits already, whatever is deleted.
    assert_eq!(count(Some("custom:held")).await.expect("held"), 2);
    assert_eq!(count(Some("custom:other")).await.expect("other"), 1);
    assert_eq!(count(None).await.expect("object"), 3);
    assert!(matches!(
        count(Some("custom:none")).await,
        Err(ObjectError::NotFound)
    ));

    // One who may delete the field but not read it learns nothing of it.
    let hide = json!({"expected_version": other.version, "read_permission": "notes.secret.read"});
    world
        .owner
        .update_field(
            NOTE,
            "custom:other",
            serde_json::from_value(hide).expect("update"),
            context(),
        )
        .await
        .expect("hidden");
    for field in [Some("custom:other"), None] {
        assert!(matches!(
            count(field).await,
            Err(ObjectError::PermissionDenied)
        ));
    }
    assert_eq!(count(Some("custom:held")).await.expect("held"), 2);
    // Nor once the field is out of service, or deleted: the object's count
    // is that of the other field alone.
    let pool = world.files.pool(world.tenant).await.expect("pool");
    for change in [
        "UPDATE field_definitions SET suspended = 1 WHERE id = ?1",
        "UPDATE field_definitions SET suspended = 0, status = 'deleted', \
           deleted_at = updated_at WHERE id = ?1",
    ] {
        sqlx::query(change)
            .bind(other.id.to_string())
            .execute(&pool)
            .await
            .expect("changed");
        assert_eq!(count(None).await.expect("object"), 2, "{change}");
        assert!(matches!(
            count(Some("custom:other")).await,
            Err(ObjectError::NotFound)
        ));
    }
    let member = ObjectService::new(
        world.store.clone(),
        ObjectCaller::new(world.tenant, Uuid::now_v7(), Default::default(), Vec::new()),
    );
    for field in [Some("custom:held"), None] {
        assert!(matches!(
            member.files_going_with(NOTE, field).await,
            Err(ObjectError::PermissionDenied)
        ));
    }
}

/// The number told before a deletion is what the deletion adds to the files
/// that wait: not those that wait already, nor those the purge passes over.
#[tokio::test]
async fn the_count_before_a_deletion_is_what_it_leaves_to_be_erased() {
    for whole_object in [false, true] {
        let world = World::new().await;
        let held = world.held_field().await;
        let earlier = json!({"name": "old", "label": "Old", "field_type": "text"});
        let earlier = serde_json::from_value(earlier).expect("field");
        let earlier = world.owner.create_field(NOTE, earlier, context());
        let earlier = earlier.await.expect("field");
        let live = world.add(NOTE, json!({"name": "Live"})).await;
        let binned = world.add(NOTE, json!({"name": "Old"})).await;
        world.file(&live, held.id).await;
        world.removed_file(&live, held.id).await;
        world.file(&binned, held.id).await;
        world.file(&live, earlier.id).await;
        world.delete(NOTE, &binned).await;
        let deleted = world
            .owner
            .delete_field(NOTE, &earlier.api_name, earlier.version, context());
        deleted.await.expect("deleted");
        if !whole_object {
            // A record the bin holds for a turned-off plugin. An object a
            // plugin's details belong to cannot be deleted.
            let installer = world.install_plugin().await;
            let master = json!({
                "name": "note", "label": "Note", "field_type": "master_detail",
                "reference_object": NOTE,
            });
            let master = serde_json::from_value(master).expect("field");
            let master = world.owner.create_field(TICKET, master, context());
            master.await.expect("master-detail");
            let roof = world.add(NOTE, json!({"name": "Roof"})).await;
            let ticket = json!({"name": "Slates", "custom:note": roof.public_id});
            world.add(TICKET, ticket).await;
            world.file(&roof, held.id).await;
            world.delete(NOTE, &roof).await;
            let off = installer.suspend_plugin_objects(PLUGIN, context());
            off.await.expect("off");
        }

        let field = (!whole_object).then_some(held.api_name.as_str());
        let told = world.owner.files_going_with(NOTE, field).await;
        let before = world.status().await.files;
        assert_eq!(before, [waiting(NOTE, "Notes", 2)]);
        if whole_object {
            let (object, _) = world.owner.describe(NOTE).await.expect("object");
            let deleted = world.owner.delete_object(NOTE, object.version, context());
            deleted.await.expect("deleted");
        } else {
            let deleted = world
                .owner
                .delete_field(NOTE, &held.api_name, held.version, context());
            deleted.await.expect("deleted");
        }
        assert_eq!(told.expect("count"), 2);
        assert_eq!(world.status().await.files, [waiting(NOTE, "Notes", 4)]);
    }
}
