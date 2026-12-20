//! The Contacts-to-engine migration on every backend pair (ADR 0035 §2):
//! the dry run, a blocked start, a copy that resumes after an
//! interruption, verification, a catch-up with later changes, and the
//! copied records as the engine serves them.

#![allow(dead_code)]

use chrono::{DateTime, Utc};
use contacts_engine_migration::*;
use contacts_plugin::store::{Actor, ContactsStore};
use contacts_plugin::{
    ContactCustomFieldTarget, ContactCustomFieldType, ContactsAuthorization,
    ContactsMutationContext, ContactsService, CreateCustomFieldDefinition, CreateOrganisation,
    CreatePerson, DataClassification, EngineMigration, EngineMigrationPhase,
    UpdateCustomFieldDefinition, UpdateOrganisation, UpdatePerson,
    ORGANISATIONS_CUSTOM_FIELDS_READ_PERMISSION, ORGANISATIONS_READ_PERMISSION,
    ORGANISATIONS_WRITE_PERMISSION, PEOPLE_CUSTOM_FIELDS_READ_PERMISSION, PEOPLE_READ_PERMISSION,
    PEOPLE_WRITE_PERMISSION, SETTINGS_MANAGE_PERMISSION,
};
use contacts_plugin::{
    ContactSort, ContactsError, ListRequest, Person, RecordStatus as ContactsStatus,
    SortDirection as ContactsDirection,
};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

fn contacts(store: &Arc<dyn ContactsStore>, tenant: Uuid, member: Uuid) -> ContactsService {
    ContactsService::with_store(
        store.clone(),
        ContactsAuthorization::new(
            tenant,
            member,
            [
                PEOPLE_READ_PERMISSION,
                PEOPLE_WRITE_PERMISSION,
                ORGANISATIONS_READ_PERMISSION,
                ORGANISATIONS_WRITE_PERMISSION,
                SETTINGS_MANAGE_PERMISSION,
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        ),
    )
}

fn context() -> ContactsMutationContext {
    ContactsMutationContext::new(Uuid::now_v7())
}

fn person(name: &str, organisation: Option<&str>) -> CreatePerson {
    CreatePerson {
        full_name: name.into(),
        email: None,
        telephone: None,
        organisation_id: organisation.map(str::to_owned),
        tags: Vec::new(),
        custom_fields: BTreeMap::new(),
    }
}

fn organisation(name: &str) -> CreateOrganisation {
    CreateOrganisation {
        name: name.into(),
        email: None,
        telephone: None,
        custom_fields: BTreeMap::new(),
    }
}

/// Stores keep times to the microsecond.
fn micros(at: DateTime<Utc>) -> i64 {
    at.timestamp_micros()
}

async fn install(objects: &Arc<dyn ObjectStore>, tenant: Uuid, member: Uuid) {
    let manifest =
        Manifest::parse_toml(include_str!("../../../plugin.toml")).expect("the Contacts manifest");
    let installer = ObjectService::new(
        objects.clone(),
        ObjectCaller::plugin_installer(tenant, member, "platform.contacts"),
    );
    installer
        .install_plugin_objects(&manifest, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("install");
    installer
        .resume_plugin_objects("platform.contacts", MutationContext::new(Uuid::now_v7()))
        .await
        .expect("enable");
}

/// Installs and enables Activities, which names Person in Who and both
/// Contacts objects in Related to once they are in service (ADR 0035 §7).
async fn install_activities(objects: &Arc<dyn ObjectStore>, tenant: Uuid, member: Uuid) {
    let manifest = Manifest::parse_toml(include_str!("../../../../activities/plugin.toml"))
        .expect("the Activities manifest");
    let installer = ObjectService::new(
        objects.clone(),
        ObjectCaller::plugin_installer(tenant, member, "platform.activities"),
    );
    installer
        .install_plugin_objects(&manifest, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("install Activities");
    installer
        .resume_plugin_objects("platform.activities", MutationContext::new(Uuid::now_v7()))
        .await
        .expect("enable Activities");
}

/// The entries Activities' manifest names for Person and Organisation, as
/// `(object, field, target)`.
fn activities_entries() -> Vec<(String, String, String)> {
    let mut entries = Vec::new();
    for object in ["platform.activities:event", "platform.activities:task"] {
        for (field, target) in [
            ("platform.activities:related_to", ORGANISATION),
            ("platform.activities:related_to", PERSON),
            ("platform.activities:who", PERSON),
        ] {
            entries.push((object.to_owned(), field.to_owned(), target.to_owned()));
        }
    }
    entries
}

fn joined(report: &CutoverReport) -> Vec<(String, String, String)> {
    let mut joined: Vec<_> = report
        .joined
        .iter()
        .map(|entry| {
            (
                entry.object.clone(),
                entry.field.clone(),
                entry.target.clone(),
            )
        })
        .collect();
    joined.sort();
    joined
}

/// Runs Contacts' engine-events consumer over the engine events a workspace
/// published so far, as the worker does, and returns the v1 custom-field
/// definition events it published: `(event type, payload, causation)`.
/// Stores without the worker pass `None`.
pub type Translate = Option<
    Arc<
        dyn Fn(
                Uuid,
            ) -> std::pin::Pin<
                Box<
                    dyn std::future::Future<Output = Vec<(String, serde_json::Value, Uuid)>> + Send,
                >,
            > + Send
            + Sync,
    >,
>;

/// Writes one activity entry, as Contacts' projection worker does after a
/// change, at the event's own time: `(tenant, entity type, public id,
/// entity version, occurred at)`.
pub type WriteActivity = Arc<
    dyn Fn(
            Uuid,
            &'static str,
            String,
            i64,
            DateTime<Utc>,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

/// Runs a scenario on a thread with a large stack: the scenarios are long,
/// and the engine's calls in a debug build go deep.
pub fn on_large_stack<F>(scenario: impl FnOnce() -> F + Send + 'static)
where
    F: std::future::Future<Output = ()>,
{
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime")
                .block_on(scenario())
        })
        .expect("a thread")
        .join()
        .expect("the scenario");
}

pub async fn run(
    store: Arc<dyn ContactsStore>,
    objects: Arc<dyn ObjectStore>,
    tenant: Uuid,
    other_tenant: Uuid,
    write_activity: WriteActivity,
    translate: Translate,
) {
    let member = Uuid::now_v7();
    let former = Uuid::now_v7();
    install(&objects, tenant, member).await;
    let service = contacts(&store, tenant, member);
    let by_former = contacts(&store, tenant, former);

    // --- A workspace as Contacts holds it ---------------------------------
    let acme = service
        .create_organisation(organisation("Acme"), context())
        .await
        .expect("acme");
    let globex = by_former
        .create_organisation(organisation("Globex"), context())
        .await
        .expect("globex");
    let mut ada = person("  Ada   Lovelace ", Some(&acme.public_id));
    ada.email = Some("ada@example.org".into());
    ada.tags = vec!["VIP".into(), "Speaker".into()];
    ada.telephone = Some("ext twelve".into());
    let ada = service.create_person(ada, context()).await.expect("ada");
    let plato = by_former
        .create_person(person("Plato", None), context())
        .await
        .expect("plato");
    let ludwig = service
        .create_person(
            person("Ludwig van Beethoven", Some(&globex.public_id)),
            context(),
        )
        .await
        .expect("ludwig");
    let ludwig = service
        .archive_person(&ludwig.public_id, ludwig.version, context())
        .await
        .expect("archive");
    let binned = service
        .create_person(person("Binned Person", None), context())
        .await
        .expect("binned");
    let binned = service
        .delete_person(&binned.public_id, binned.version, context())
        .await
        .expect("delete");

    let members = BTreeSet::from([member]);
    let migration = Migration::new(
        store.clone(),
        objects.clone(),
        tenant,
        member,
        members.clone(),
    );

    // --- The dry run reports, writes nothing, and blocks on a refusal ----
    let report = migration.dry_run().await.expect("dry run");
    assert_eq!(
        (
            report.organisations.active,
            report.organisations.without_owner
        ),
        (2, 1),
        "Globex's creator is no longer a member"
    );
    assert_eq!(
        (
            report.people.active,
            report.people.archived,
            report.people.deleted,
            report.people.without_owner
        ),
        (2, 1, 1, 1)
    );
    assert_eq!(report.long_names, vec![ludwig.public_id.clone()]);
    assert_eq!(
        report
            .people
            .refused
            .iter()
            .map(|refusal| (refusal.public_id.as_str(), refusal.field.as_str()))
            .collect::<Vec<_>>(),
        vec![(ada.public_id.as_str(), "platform.contacts:telephone")],
        "Contacts never checked telephone numbers"
    );
    assert_eq!(
        report.blockers.iter().map(|b| b.code).collect::<Vec<_>>(),
        vec![BLOCKED_REFUSED]
    );
    assert!(matches!(
        migration.copy().await,
        Err(MigrationError::Blocked(blocked)) if blocked.blockers[0].code == BLOCKED_REFUSED
    ));
    assert_eq!(
        migration.state().await.expect("state"),
        None,
        "nothing written"
    );

    // Fixed through the Contacts API, it passes.
    let ada = service
        .update_person(
            &ada.public_id,
            UpdatePerson {
                expected_version: ada.version,
                full_name: ada.full_name.clone(),
                email: ada.email.clone(),
                telephone: Some("+44 20 7946 0018".into()),
                organisation_id: Some(acme.public_id.clone()),
                tags: ada.tags.clone(),
                custom_fields: BTreeMap::new(),
            },
            context(),
        )
        .await
        .expect("fix the telephone");
    assert!(migration.dry_run().await.expect("again").can_start());

    // --- An interrupted copy resumes ---------------------------------------
    // As if a run finished the organisations, wrote Ada's batch and stopped
    // before its checkpoint.
    let engine = ObjectService::new(objects.clone(), ObjectCaller::migrator(tenant, member));
    engine
        .import_records(
            ORGANISATION,
            vec![
                organisation_record(&acme, &[], &members),
                organisation_record(&globex, &[], &members),
            ],
            0,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("the organisations' pass");
    engine
        .import_records(
            PERSON,
            vec![person_record(&ada, &[], &members)],
            0,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("an earlier batch");
    {
        let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
        tx.save_engine_migration(
            tenant,
            &EngineMigration {
                phase: EngineMigrationPhase::Copying,
                checkpoint: json!({
                    "organisations_done": true,
                    "organisations_after": acme.id.max(globex.id),
                }),
                checksums: json!({}),
                cutover_at: None,
                rollback_deadline: None,
                version: 0,
                updated_at: Utc::now(),
            },
            None,
        )
        .await
        .expect("an interrupted state");
        tx.commit().await.expect("commit");
    }
    // Contacts stays writable meanwhile: an organisation the pass did not
    // see, and a person pointing at it.
    let initech = service
        .create_organisation(organisation("Initech"), context())
        .await
        .expect("initech");
    let peter = service
        .create_person(person("Peter Gibbons", Some(&initech.public_id)), context())
        .await
        .expect("peter");
    let copied = migration.copy().await.expect("copy");
    assert_eq!(
        (copied.organisations, copied.people, copied.already_there),
        (1, 4, 1),
        "Initech comes with Peter; Ada's batch is not written twice"
    );
    assert_eq!(copied.state.people.count, 5);
    let state = migration.state().await.expect("state").expect("written");
    assert_eq!(state.phase, EngineMigrationPhase::Copied);
    assert_eq!(
        state.checksums,
        serde_json::to_value(&copied.state).expect("json")
    );
    assert!(matches!(
        migration.copy().await,
        Err(MigrationError::Phase(EngineMigrationPhase::Copied))
    ));

    // --- Verified as copied ---------------------------------------------
    let verified = migration.verify().await.expect("verify");
    assert!(verified.passed, "the copy matches: {verified:?}");
    assert_eq!(
        verified.people.contacts,
        StateCounts {
            active: 3,
            archived: 1,
            deleted: 1
        }
    );
    assert_eq!(verified.people.contacts_digest, copied.state.people);

    // --- Contacts moves on; verification sees how ------------------------
    let acme_renamed = service
        .update_organisation(
            &acme.public_id,
            UpdateOrganisation {
                expected_version: acme.version,
                name: "Acme Ltd".into(),
                email: None,
                telephone: None,
                custom_fields: BTreeMap::new(),
            },
            context(),
        )
        .await
        .expect("rename");
    let plato_now = service
        .archive_person(&plato.public_id, plato.version, context())
        .await
        .expect("archive plato");
    let peter_now = service
        .delete_person(&peter.public_id, peter.version, context())
        .await
        .expect("bin peter");
    let hooli = service
        .create_organisation(organisation("Hooli"), context())
        .await
        .expect("hooli");
    let grace = service
        .create_person(person("Grace Hopper", Some(&hooli.public_id)), context())
        .await
        .expect("grace");
    // A record Contacts no longer holds, as after a purge.
    let ghost = {
        let mut ghost = person_record(&plato, &[], &members);
        ghost.id = Uuid::now_v7();
        let plato_id = platform_id::PublicId::parse(&plato.public_id).expect("id");
        ghost.public_id = platform_id::PublicId::new(plato_id.prefix(), 90)
            .expect("id")
            .as_str()
            .to_owned();
        ghost
    };
    engine
        .import_records(
            PERSON,
            vec![ghost.clone()],
            0,
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("ghost");
    let behind = migration.verify().await.expect("verify");
    assert!(!behind.passed);
    assert_eq!(behind.organisations.different, vec![acme.public_id.clone()]);
    assert_eq!(behind.organisations.missing, vec![hooli.public_id.clone()]);
    let mut different = behind.people.different.clone();
    different.sort();
    let mut expected = vec![plato.public_id.clone(), peter.public_id.clone()];
    expected.sort();
    assert_eq!(different, expected);
    assert_eq!(behind.people.missing, vec![grace.public_id.clone()]);
    assert_eq!(behind.people.extra, vec![ghost.public_id.clone()]);

    // --- A catch-up brings the engine level ------------------------------
    let caught = migration.catch_up().await.expect("catch up");
    assert!(caught.settled);
    assert_eq!(
        caught.passes,
        vec![PassReport {
            organisations: ObjectChanges {
                added: 1,
                replaced: 1,
                removed: 0
            },
            people: ObjectChanges {
                added: 1,
                replaced: 2,
                removed: 1
            },
        }],
        "one pass: fewer than {CATCH_UP_SETTLED} changes"
    );
    let verified = migration.verify().await.expect("verify");
    assert!(verified.passed, "level again: {verified:?}");
    // A second catch-up finds nothing.
    let again = migration.catch_up().await.expect("again");
    assert_eq!(again.passes, vec![PassReport::default()]);
    let state = migration.state().await.expect("state").expect("written");
    assert_eq!(state.phase, EngineMigrationPhase::Copied);
    assert_eq!(state.checkpoint["catch_up_passes"], json!(2));
    assert_eq!(
        state.checkpoint["verified"],
        json!(false),
        "a catch-up after the verification unsettles it"
    );
    // Activity Contacts records after the catch-up compared the record:
    // the record is unchanged, but the engine lacks the entry.
    let newer = Utc::now();
    write_activity(
        tenant,
        "organisation",
        acme.public_id.clone(),
        acme_renamed.version,
        newer,
    )
    .await;
    let short = migration.verify().await.expect("verify");
    assert!(!short.passed);
    assert_eq!(
        short.organisations.history_short,
        vec![acme.public_id.clone()]
    );
    assert!(short.organisations.different.is_empty());
    let late = migration.catch_up().await.expect("late activity");
    assert_eq!(late.passes[0].organisations.replaced, 1);
    assert_eq!(late.passes[0].total(), 1);
    assert!(migration.verify().await.expect("verify").passed);
    // An older event projected later still: it sorts before the entry the
    // engine holds, which must not be sent again.
    let older = newer - chrono::Duration::minutes(5);
    write_activity(
        tenant,
        "organisation",
        acme.public_id.clone(),
        acme_renamed.version,
        older,
    )
    .await;
    let short = migration.verify().await.expect("verify");
    assert_eq!(
        short.organisations.history_short,
        vec![acme.public_id.clone()]
    );
    let late = migration.catch_up().await.expect("older activity");
    assert_eq!(late.passes[0].total(), 1);
    assert!(migration.verify().await.expect("verify").passed);
    let again = migration.catch_up().await.expect("again");
    assert_eq!(again.passes, vec![PassReport::default()], "sent once");

    // --- A catch-up that fails part way leaves the workspace unverified --
    assert!(migration.verify().await.expect("verify").passed);
    let globex_now = service
        .get_organisation(&globex.public_id)
        .await
        .expect("globex");
    service
        .update_organisation(
            &globex.public_id,
            UpdateOrganisation {
                expected_version: globex_now.version,
                name: "Globex Corporation".into(),
                email: None,
                telephone: None,
                custom_fields: BTreeMap::new(),
            },
            context(),
        )
        .await
        .expect("rename globex");
    let ada_current = service.get_person(&ada.public_id).await.expect("ada");
    let edit = |version: i64, telephone: Option<String>| UpdatePerson {
        expected_version: version,
        full_name: ada_current.full_name.clone(),
        email: ada_current.email.clone(),
        telephone,
        organisation_id: Some(acme.public_id.clone()),
        tags: ada_current.tags.clone(),
        custom_fields: BTreeMap::new(),
    };
    let ada_bad = service
        .update_person(
            &ada.public_id,
            edit(ada_current.version, Some("ext twelve".into())),
            context(),
        )
        .await
        .expect("a telephone Contacts never checked");
    assert!(
        migration.catch_up().await.is_err(),
        "the engine refuses the telephone, after Globex's batch committed"
    );
    let state = migration.state().await.expect("state").expect("written");
    assert_eq!(
        state.checkpoint["verified"],
        json!(false),
        "no verification survives a partial catch-up"
    );
    service
        .update_person(
            &ada.public_id,
            edit(ada_bad.version, ada_current.telephone.clone()),
            context(),
        )
        .await
        .expect("fixed");
    migration.catch_up().await.expect("caught up");
    assert!(migration.verify().await.expect("verify").passed);
    // Only a copied workspace catches up or verifies.
    let fresh = Migration::new(
        store.clone(),
        objects.clone(),
        Uuid::now_v7(),
        member,
        members.clone(),
    );
    assert!(matches!(
        fresh.catch_up().await,
        Err(MigrationError::Phase(EngineMigrationPhase::Legacy))
    ));
    assert!(matches!(
        fresh.verify().await,
        Err(MigrationError::Phase(EngineMigrationPhase::Legacy))
    ));

    // --- The engine holds them, as ADR 0035 §1 maps them -----------------
    let installer = ObjectService::new(
        objects.clone(),
        ObjectCaller::plugin_installer(tenant, member, "platform.contacts"),
    );
    installer
        .wake_plugin_objects(
            "platform.contacts",
            &[PERSON, ORGANISATION],
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("wake, as a cutover will");
    let admin = ObjectService::new(
        objects.clone(),
        ObjectCaller::new(
            tenant,
            member,
            [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Vec::new(),
        ),
    );
    let read = admin
        .get_record(ORGANISATION, &acme.public_id, true)
        .await
        .expect("acme");
    assert_eq!(read.name, "Acme Ltd");
    assert_eq!(read.version, acme_renamed.version);
    let (history, _) = admin
        .record_history(ORGANISATION, &acme.public_id, None, None)
        .await
        .expect("history");
    assert_eq!(
        history
            .entries
            .iter()
            .map(|entry| micros(entry.changed_at))
            .collect::<Vec<_>>(),
        vec![micros(newer), micros(older)],
        "both late entries, once each; the earlier batch brought none"
    );
    // The engine's activity has them too, with their versions, under the
    // same ids, so the catch-up sent each once (ADR 0017, "Record
    // activity").
    let activity = admin
        .record_activity(ORGANISATION, &acme.public_id, None, None)
        .await
        .expect("activity");
    let mut ids: Vec<_> = activity.entries.iter().map(|entry| entry.id).collect();
    let mut held: Vec<_> = history.entries.iter().map(|entry| entry.id).collect();
    ids.sort();
    held.sort();
    assert_eq!(ids, held);
    assert!(activity
        .entries
        .iter()
        .all(|entry| entry.version == acme_renamed.version));
    let read = admin
        .get_record(PERSON, &grace.public_id, true)
        .await
        .expect("grace");
    assert_eq!(
        read.values["platform.contacts:organisation"],
        json!(hooli.public_id)
    );
    assert!(admin
        .get_record(PERSON, &ghost.public_id, true)
        .await
        .is_err());
    let read = admin
        .get_record(PERSON, &peter.public_id, true)
        .await
        .expect("peter");
    assert_eq!(
        read.deleted_at.map(micros),
        peter_now.deleted_at.map(micros)
    );
    let read = admin
        .get_record(PERSON, &plato.public_id, true)
        .await
        .expect("plato");
    assert_eq!(
        read.archived_at.map(micros),
        plato_now.archived_at.map(micros)
    );
    let read = admin
        .get_record(PERSON, &ada.public_id, true)
        .await
        .expect("ada");
    assert_eq!(read.id, ada.id);
    assert_eq!(read.name, "Ada Lovelace", "composed from the split parts");
    assert_eq!(read.values["platform.contacts:first_name"], json!("Ada"));
    assert_eq!(
        read.values["platform.contacts:last_name"],
        json!("Lovelace")
    );
    assert_eq!(
        read.values["platform.contacts:organisation"],
        json!(acme.public_id)
    );
    assert_eq!(
        read.values["platform.contacts:tags"],
        json!(["VIP", "Speaker"])
    );
    assert_eq!(
        read.values["platform.contacts:email"],
        json!("ada@example.org")
    );
    assert_eq!(read.owner_id, Some(member));
    let ada_now = service.get_person(&ada.public_id).await.expect("ada");
    assert_eq!(read.version, ada_now.version);
    assert_eq!(micros(read.created_at), micros(ada.created_at));
    assert_eq!(micros(read.updated_at), micros(ada_now.updated_at));
    let read = admin
        .get_record(PERSON, &peter.public_id, true)
        .await
        .expect("peter");
    assert_eq!(
        read.values["platform.contacts:organisation"],
        json!(initech.public_id)
    );
    admin
        .get_record(ORGANISATION, &initech.public_id, true)
        .await
        .expect("initech");
    let read = admin
        .get_record(PERSON, &plato.public_id, true)
        .await
        .expect("plato");
    assert_eq!(read.name, "Plato");
    assert_eq!(read.owner_id, None, "his creator left");
    let read = admin
        .get_record(PERSON, &ludwig.public_id, true)
        .await
        .expect("ludwig");
    assert_eq!(
        read.values["platform.contacts:first_name"],
        json!("Ludwig van")
    );
    assert_eq!(read.archived_at.map(micros), ludwig.archived_at.map(micros));
    let read = admin
        .get_record(PERSON, &binned.public_id, true)
        .await
        .expect("binned");
    assert_eq!(read.deleted_at.map(micros), binned.deleted_at.map(micros));

    // --- The v1 reads, served by the engine (ADR 0035 §3) ----------------
    assert!(
        !contacts_plugin::engine::engine_serves(store.as_ref(), tenant)
            .await
            .expect("phase"),
        "Contacts serves a copied workspace"
    );
    {
        let state = migration.state().await.expect("state").expect("kept");
        let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
        tx.save_engine_migration(
            tenant,
            &EngineMigration {
                phase: EngineMigrationPhase::Engine,
                ..state.clone()
            },
            Some(state.version),
        )
        .await
        .expect("as a cutover will");
        tx.commit().await.expect("commit");
    }
    assert!(
        contacts_plugin::engine::engine_serves(store.as_ref(), tenant)
            .await
            .expect("phase")
    );
    let json_fields = contacts_plugin::engine::Definitions::load(&admin, tenant)
        .await
        .expect("the engine serves it");
    let engine_reads =
        contacts_plugin::engine::EngineContacts::new(admin.clone(), tenant, json_fields);
    // The same person either way, but for the touch, which the copy moved.
    let v1 = |value: serde_json::Value, extensions: &platform_extensions::ExtensionValues| {
        let mut value = value;
        let object = value.as_object_mut().expect("an object");
        object.remove("touched_at");
        object.insert("extensions".into(), json!(extensions));
        value
    };
    let person_v1 = |person: &Person| {
        let mut value = v1(
            serde_json::to_value(person).expect("json"),
            &person.extensions,
        );
        value["created_by"] = json!(person.created_by);
        value["updated_by"] = json!(person.updated_by);
        value
    };
    for (public_id, deleted) in [
        (&ada.public_id, false),
        (&plato.public_id, false),
        (&ludwig.public_id, false),
        (&peter.public_id, true),
        (&grace.public_id, false),
        (&binned.public_id, true),
    ] {
        let contacts_side = service
            .read_person(public_id, deleted)
            .await
            .expect("from Contacts");
        let engine_side = engine_reads
            .read_person(public_id, deleted)
            .await
            .expect("from the engine");
        // The name is composed from its parts, split by §1's rule: white
        // space collapsed, where Contacts kept it as typed.
        let mut expected = person_v1(&contacts_side);
        expected["full_name"] = json!(contacts_side
            .full_name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "));
        assert_eq!(person_v1(&engine_side), expected, "{public_id}");
    }
    assert!(matches!(
        engine_reads.read_person(&binned.public_id, false).await,
        Err(ContactsError::NotFound)
    ));
    // The activity timeline: the same entries as Contacts kept, under
    // their event ids, with their versions, actors and times.
    let timeline = |entries: Vec<contacts_plugin::ActivityEntry>| {
        let mut entries: Vec<_> = entries
            .into_iter()
            .map(|entry| {
                (
                    entry.event_id,
                    entry.action,
                    entry.entity_version,
                    entry.actor_id,
                    micros(entry.occurred_at),
                )
            })
            .collect();
        entries.sort();
        entries
    };
    let kept = timeline(
        service
            .organisation_activity(&acme.public_id)
            .await
            .expect("from Contacts"),
    );
    assert!(!kept.is_empty(), "acme has activity to compare");
    assert_eq!(
        timeline(
            engine_reads
                .organisation_activity(&acme.public_id)
                .await
                .expect("from the engine")
        ),
        kept
    );
    // As in v1, a record in the recycle bin shows none.
    assert!(matches!(
        engine_reads.person_activity(&binned.public_id).await,
        Err(ContactsError::NotFound)
    ));
    // Lists: the same records in the same order, page after page.
    async fn ids_from<F, Fut>(mut page: F) -> Vec<String>
    where
        F: FnMut(Option<String>) -> Fut,
        Fut: std::future::Future<Output = contacts_plugin::Page<Person>>,
    {
        let mut ids = Vec::new();
        let mut cursor = None;
        loop {
            let found = page(cursor).await;
            ids.extend(found.data.into_iter().map(|person| person.public_id));
            match found.next_cursor {
                Some(next) => cursor = Some(next),
                None => return ids,
            }
        }
    }
    let requests = [
        ListRequest::default(),
        ListRequest {
            status: ContactsStatus::Archived,
            ..ListRequest::default()
        },
        ListRequest {
            status: ContactsStatus::All,
            ..ListRequest::default()
        },
        ListRequest {
            status: ContactsStatus::Deleted,
            ..ListRequest::default()
        },
        ListRequest {
            search: Some("LO".into()),
            status: ContactsStatus::All,
            ..ListRequest::default()
        },
        ListRequest {
            email: Some("ADA@example.org".into()),
            ..ListRequest::default()
        },
        ListRequest {
            organisation_id: Some(acme.public_id.clone()),
            ..ListRequest::default()
        },
        ListRequest {
            sort: ContactSort::CreatedAt,
            direction: ContactsDirection::Desc,
            status: ContactsStatus::All,
            limit: 2,
            ..ListRequest::default()
        },
        ListRequest {
            sort: ContactSort::UpdatedAt,
            limit: 1,
            ..ListRequest::default()
        },
    ];
    for request in requests {
        let from_contacts = ids_from(|cursor| {
            let request = ListRequest {
                cursor,
                ..request.clone()
            };
            let service = &service;
            async move { service.list_people(request).await.expect("Contacts list") }
        })
        .await;
        let from_engine = ids_from(|cursor| {
            let request = ListRequest {
                cursor,
                ..request.clone()
            };
            let engine_reads = &engine_reads;
            async move {
                engine_reads
                    .list_people(request)
                    .await
                    .expect("engine list")
            }
        })
        .await;
        assert!(!from_contacts.is_empty() || request.status == ContactsStatus::Active);
        assert_eq!(from_engine, from_contacts, "{request:?}");
    }
    let organisations = engine_reads
        .list_organisations(ListRequest {
            status: ContactsStatus::All,
            ..ListRequest::default()
        })
        .await
        .expect("organisations")
        .data
        .into_iter()
        .map(|organisation| organisation.name)
        .collect::<Vec<_>>();
    let from_contacts = service
        .list_organisations(ListRequest {
            status: ContactsStatus::All,
            ..ListRequest::default()
        })
        .await
        .expect("organisations")
        .data
        .into_iter()
        .map(|organisation| organisation.name)
        .collect::<Vec<_>>();
    assert_eq!(organisations, from_contacts);
    // A cursor Contacts issued before cutover is refused: start again.
    let old = service
        .list_people(ListRequest {
            limit: 1,
            ..ListRequest::default()
        })
        .await
        .expect("a page")
        .next_cursor
        .expect("a cursor");
    assert!(matches!(
        engine_reads
            .list_people(ListRequest {
                limit: 1,
                cursor: Some(old),
                ..ListRequest::default()
            })
            .await,
        Err(ContactsError::InvalidCursor)
    ));
    // As are an engine cursor taken to another query, and nonsense.
    let engine_cursor = engine_reads
        .list_people(ListRequest {
            limit: 1,
            ..ListRequest::default()
        })
        .await
        .expect("a page")
        .next_cursor
        .expect("a cursor");
    for cursor in [engine_cursor, "e1.nonsense".to_owned()] {
        assert!(matches!(
            engine_reads
                .list_people(ListRequest {
                    limit: 1,
                    cursor: Some(cursor),
                    sort: ContactSort::CreatedAt,
                    ..ListRequest::default()
                })
                .await,
            Err(ContactsError::InvalidCursor)
        ));
    }
    assert!(matches!(
        engine_reads
            .list_organisations(ListRequest {
                organisation_id: Some(acme.public_id.clone()),
                ..ListRequest::default()
            })
            .await,
        Err(ContactsError::Validation(_))
    ));
    // The engine reads as the member: one who may not read people sees none.
    let outsider = contacts_plugin::engine::EngineContacts::new(
        ObjectService::new(
            objects.clone(),
            ObjectCaller::new(tenant, Uuid::now_v7(), BTreeSet::new(), Vec::new()),
        ),
        tenant,
        contacts_plugin::engine::Definitions::default(),
    );
    assert!(matches!(
        outsider.read_person(&ada.public_id, false).await,
        Err(ContactsError::NotFound)
    ));

    // The engine numbers new records past every id Contacts issued.
    let next = admin
        .create_record(
            PERSON,
            &json!({"platform.contacts:last_name": "Newcomer"})
                .as_object()
                .cloned()
                .expect("body"),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("a new person");
    assert_eq!(
        platform_id::PublicId::parse(&next.public_id)
            .expect("id")
            .sequence(),
        Some(91),
        "past every id Contacts issued, and every id imported, removed or not"
    );

    // --- The v1 writes, served by the engine (ADR 0035 §3) ---------------
    let write = |name: &str| CreatePerson {
        full_name: name.into(),
        email: Some("new@example.org".into()),
        telephone: Some("+44 20 7946 0999".into()),
        organisation_id: Some(hooli.public_id.clone()),
        tags: vec!["Lead".into()],
        custom_fields: BTreeMap::new(),
    };
    let made = engine_reads
        .create_person(write("  Mary   Somerville "), None, context())
        .await
        .expect("a person through the engine");
    assert_eq!(made.full_name, "Mary Somerville", "composed from the split");
    assert_eq!(
        made.organisation_public_id.as_deref(),
        Some(hooli.public_id.as_str())
    );
    assert_eq!(made.tags, vec!["Lead".to_owned()]);
    assert_eq!(made.version, 1);
    let read = admin
        .get_record(PERSON, &made.public_id, false)
        .await
        .expect("on the engine");
    assert_eq!(read.values["platform.contacts:first_name"], json!("Mary"));
    assert_eq!(
        read.values["platform.contacts:last_name"],
        json!("Somerville")
    );
    // v1's checks come first, with v1's codes.
    let refused = |error: ContactsError| match error {
        ContactsError::Validation(issues) => issues
            .into_iter()
            .map(|issue| (issue.field, issue.code))
            .collect::<Vec<_>>(),
        other => panic!("expected a validation error, got {other:?}"),
    };
    let mut nameless = write("Nameless");
    nameless.full_name = "   ".into();
    assert_eq!(
        refused(
            engine_reads
                .create_person(nameless, None, context())
                .await
                .expect_err("no name")
        )[0]
        .0,
        "full_name"
    );
    // The engine's own checks follow, under v1's field names.
    let mut ringing = write("Ringing");
    ringing.telephone = Some("ext twelve".into());
    assert_eq!(
        refused(
            engine_reads
                .create_person(ringing, None, context())
                .await
                .expect_err("a telephone the engine refuses")
        )
        .into_iter()
        .map(|(field, _)| field)
        .collect::<Vec<_>>(),
        vec!["telephone".to_owned()]
    );
    let mut stray = write("Stray");
    let hooli_id = platform_id::PublicId::parse(&hooli.public_id).expect("id");
    stray.organisation_id = Some(
        platform_id::PublicId::new(hooli_id.prefix(), 999)
            .expect("id")
            .as_str()
            .to_owned(),
    );
    assert!(matches!(
        engine_reads.create_person(stray, None, context()).await,
        Err(ContactsError::NotFound)
    ));
    // A PUT is the whole record: what it leaves out is cleared.
    let updated = engine_reads
        .update_person(
            &made.public_id,
            UpdatePerson {
                expected_version: made.version,
                full_name: "Mary Fairfax Somerville".into(),
                email: None,
                telephone: None,
                organisation_id: None,
                tags: Vec::new(),
                custom_fields: BTreeMap::new(),
            },
            None,
            context(),
        )
        .await
        .expect("a whole-record update");
    assert_eq!(updated.version, 2);
    assert_eq!(updated.full_name, "Mary Fairfax Somerville");
    // Each engine write is on the v1 timeline, newest first, with the
    // version it left the record at.
    let steps = |entries: Vec<contacts_plugin::ActivityEntry>| -> Vec<(String, i64)> {
        entries
            .into_iter()
            .map(|entry| (entry.action, entry.entity_version))
            .collect()
    };
    assert_eq!(
        steps(
            engine_reads
                .person_activity(&made.public_id)
                .await
                .expect("activity")
        ),
        vec![("updated".to_owned(), 2), ("created".to_owned(), 1)]
    );
    assert_eq!(
        (
            updated.email.as_deref(),
            updated.telephone.as_deref(),
            updated.organisation_public_id.as_deref()
        ),
        (None, None, None)
    );
    assert!(updated.tags.is_empty());
    let stale = UpdatePerson {
        expected_version: made.version,
        full_name: "Stale".into(),
        email: None,
        telephone: None,
        organisation_id: None,
        tags: Vec::new(),
        custom_fields: BTreeMap::new(),
    };
    assert!(matches!(
        engine_reads
            .update_person(&made.public_id, stale.clone(), None, context())
            .await,
        Err(ContactsError::VersionConflict)
    ));
    // Archived records refuse edits, as in v1, and archive once.
    let archived = engine_reads
        .archive_person(&made.public_id, updated.version, context())
        .await
        .expect("archive");
    assert!(archived.archived_at.is_some());
    assert!(matches!(
        engine_reads
            .update_person(
                &made.public_id,
                UpdatePerson {
                    expected_version: archived.version,
                    ..stale.clone()
                },
                None,
                context()
            )
            .await,
        Err(ContactsError::VersionConflict)
    ));
    assert!(matches!(
        engine_reads
            .archive_person(&made.public_id, archived.version, context())
            .await,
        Err(ContactsError::VersionConflict)
    ));
    // The recycle bin, and back.
    let other = engine_reads
        .create_person(write("Caroline Herschel"), None, context())
        .await
        .expect("another");
    let binned_now = engine_reads
        .set_person_deleted(&other.public_id, other.version, true, context())
        .await
        .expect("delete");
    assert!(binned_now.deleted_at.is_some());
    assert!(matches!(
        engine_reads.read_person(&other.public_id, false).await,
        Err(ContactsError::NotFound)
    ));
    let back = engine_reads
        .set_person_deleted(&other.public_id, binned_now.version, false, context())
        .await
        .expect("undelete");
    assert!(back.deleted_at.is_none());
    // Organisations likewise.
    let initiative = engine_reads
        .create_organisation(
            CreateOrganisation {
                name: "Analytical Engines".into(),
                email: Some("hello@engines.example".into()),
                telephone: None,
                custom_fields: BTreeMap::new(),
            },
            context(),
        )
        .await
        .expect("an organisation through the engine");
    let renamed = engine_reads
        .update_organisation(
            &initiative.public_id,
            UpdateOrganisation {
                expected_version: initiative.version,
                name: "Difference Engines".into(),
                email: None,
                telephone: None,
                custom_fields: BTreeMap::new(),
            },
            context(),
        )
        .await
        .expect("renamed");
    assert_eq!(renamed.name, "Difference Engines");
    assert_eq!(renamed.email, None, "cleared by the whole-record update");
    let archived = engine_reads
        .archive_organisation(&renamed.public_id, renamed.version, context())
        .await
        .expect("archive");
    assert!(archived.archived_at.is_some());
    // The member writes as themselves: one without object access sees none.
    assert!(matches!(
        outsider
            .create_person(write("Nobody"), None, context())
            .await,
        Err(ContactsError::NotFound | ContactsError::PermissionDenied)
    ));

    // --- An empty workspace without the engine objects is not ready ------
    let empty = Migration::new(
        store.clone(),
        objects.clone(),
        Uuid::now_v7(),
        member,
        members.clone(),
    )
    .dry_run()
    .await
    .expect("dry run");
    assert_eq!(
        empty.blockers.iter().map(|b| b.code).collect::<Vec<_>>(),
        vec![BLOCKED_OBJECTS_MISSING]
    );
    // Nor is there anything to abandon there.
    assert_eq!(
        Migration::new(
            store.clone(),
            objects.clone(),
            Uuid::now_v7(),
            member,
            members.clone(),
        )
        .abandon()
        .await
        .expect("nothing to abandon"),
        AbandonReport::default()
    );

    // --- Custom fields, and other plugins' values ---------------------------
    custom_fields(&store, &objects, other_tenant, member, &translate).await;
}

const LOYALTY: &str = r#"
manifest_version = 1
id = "example.loyalty"
name = "Loyalty"
version = "0.1.0"
description = "Loyalty"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[dependencies."platform.contacts"]
version = ">=0.1.0,<0.2.0"
reasons = ["extension"]

[[permissions]]
id = "loyalty.fields"
description = "Loyalty fields"

[[extensions.fields]]
host = "platform.contacts"
target = "platform.contacts.person"
key = "tier"
label = "Tier"
field_type = "choice"
options = [{ value = "gold", label = "Gold" }, { value = "silver", label = "Silver" }]
read_permission = "loyalty.fields"
write_permission = "loyalty.fields"

[[extensions.fields]]
host = "platform.contacts"
target = "platform.contacts.person"
key = "joined"
label = "Joined"
field_type = "date"
read_permission = "loyalty.fields"
write_permission = "loyalty.fields"
"#;

fn definition(
    api_name: &str,
    field_type: ContactCustomFieldType,
    validation_schema: serde_json::Value,
) -> CreateCustomFieldDefinition {
    CreateCustomFieldDefinition {
        applies_to: ContactCustomFieldTarget::Person,
        api_name: api_name.into(),
        label: api_name.trim_end_matches("__c").replace('_', " "),
        description: None,
        field_type,
        required: false,
        unique_per_tenant: false,
        indexed: false,
        options: if field_type == ContactCustomFieldType::Select {
            vec!["bronze".into(), "gold".into()]
        } else {
            Vec::new()
        },
        validation_schema,
        data_classification: DataClassification::Internal,
        purpose: Some("Membership".into()),
        retention_days: None,
        encrypted: false,
    }
}

/// A workspace with custom fields of several kinds, one disabled after it
/// held a value, and a value another plugin keeps on a person: all of it
/// moves, and the engine enforces what Contacts did.
async fn custom_fields(
    store: &Arc<dyn ContactsStore>,
    objects: &Arc<dyn ObjectStore>,
    tenant: Uuid,
    member: Uuid,
    translate: &Translate,
) {
    install(objects, tenant, member).await;
    // The extending plugin is installed too: its field joins Person (G6).
    let loyalty = Manifest::parse_toml(LOYALTY).expect("loyalty");
    let extender = ObjectService::new(
        objects.clone(),
        ObjectCaller::plugin_installer(tenant, member, "example.loyalty"),
    );
    extender
        .install_plugin_objects(&loyalty, MutationContext::new(Uuid::now_v7()))
        .await
        .expect("install the extender");
    extender
        .resume_plugin_objects("example.loyalty", MutationContext::new(Uuid::now_v7()))
        .await
        .expect("enable the extender");

    let service = contacts(store, tenant, member);
    let mut defined = BTreeMap::new();
    for (api_name, field_type, schema) in [
        (
            "badge__c",
            ContactCustomFieldType::Text,
            json!({"min_length": 3, "max_length": 12}),
        ),
        (
            "score__c",
            ContactCustomFieldType::Number,
            json!({"minimum": 0, "maximum": 100}),
        ),
        ("level__c", ContactCustomFieldType::Select, json!({})),
        ("profile__c", ContactCustomFieldType::Json, json!({})),
        ("old_code__c", ContactCustomFieldType::Text, json!({})),
    ] {
        let created = service
            .create_definition(definition(api_name, field_type, schema), context())
            .await
            .expect("definition");
        defined.insert(api_name, created);
    }
    // An organisation's text field may share a person's JSON field's name.
    let mut org_profile = definition("profile__c", ContactCustomFieldType::Text, json!({}));
    org_profile.applies_to = ContactCustomFieldTarget::Organisation;
    service
        .create_definition(org_profile, context())
        .await
        .expect("organisation profile");
    let mut truthy = organisation("Truthy Ltd");
    truthy.custom_fields = BTreeMap::from([("profile__c".to_owned(), json!("true"))]);
    let truthy = service
        .create_organisation(truthy, context())
        .await
        .expect("truthy");
    let mut ada = person("Ada Lovelace", None);
    ada.custom_fields = BTreeMap::from([
        ("badge__c".to_owned(), json!("B-100")),
        ("score__c".to_owned(), json!(7.25)),
        ("level__c".to_owned(), json!("gold")),
        ("profile__c".to_owned(), json!({"since": 2020})),
        ("old_code__c".to_owned(), json!("X1")),
    ]);
    let ada = service.create_person(ada, context()).await.expect("ada");
    // Contacts keeps text as typed; the engine trims it.
    let mut bea = person("Bea Spaced", None);
    bea.custom_fields = BTreeMap::from([("badge__c".to_owned(), json!("  B-200 "))]);
    let bea = service.create_person(bea, context()).await.expect("bea");
    // Disabled after it held a value: Contacts still shows it, frozen.
    let old = &defined["old_code__c"];
    service
        .disable_definition(old.id, old.version, context())
        .await
        .expect("disable");
    let contacts_manifest =
        Manifest::parse_toml(include_str!("../../../plugin.toml")).expect("Contacts");
    let catalog =
        platform_extensions::ExtensionCatalog::from_manifests([&contacts_manifest, &loyalty]);
    let patch = catalog
        .validate_patch(
            contacts_plugin::PERSON_RESOURCE,
            &BTreeMap::from([
                ("example.loyalty.tier".to_owned(), json!("gold")),
                ("example.loyalty.joined".to_owned(), json!("2021-05-01")),
            ]),
            &|_: &str, _: &str| true,
        )
        .expect("patch");
    let ada = service
        .update_person_extensions(&ada.public_id, ada.version, &patch, context())
        .await
        .expect("a loyalty tier");

    let members = BTreeSet::from([member]);
    let migration = Migration::new(store.clone(), objects.clone(), tenant, member, members);
    let report = migration.dry_run().await.expect("dry run");
    assert!(report.can_start(), "{:?}", report.blockers);
    let planned: Vec<_> = report
        .people
        .fields
        .iter()
        .map(|field| {
            (
                field.definition.as_str(),
                field.field.as_str(),
                field.field_type,
                field.read_only,
                field.rules.len(),
            )
        })
        .collect();
    assert_eq!(
        planned,
        vec![
            ("badge__c", "custom:badge", "text", false, 1),
            ("level__c", "custom:level", "picklist", false, 0),
            ("old_code__c", "custom:old_code", "text", true, 0),
            ("profile__c", "custom:profile", "long_text", false, 0),
            ("score__c", "custom:score", "number", false, 2),
        ]
    );
    assert_eq!(
        report
            .people
            .normalised
            .iter()
            .map(|change| (
                change.public_id.as_str(),
                change.field.as_str(),
                change.change
            ))
            .collect::<Vec<_>>(),
        vec![(
            bea.public_id.as_str(),
            "custom:badge",
            contacts_engine_migration::fields::TRIMMED
        )],
        "reported, not blocking"
    );
    migration.copy().await.expect("copy");

    // --- Abandoned before cutover, then copied again --------------------
    let engine = ObjectService::new(objects.clone(), ObjectCaller::migrator(tenant, member));
    let people = engine
        .imported_record_ids(PERSON)
        .await
        .expect("people")
        .len() as u64;
    let organisations = engine
        .imported_record_ids(ORGANISATION)
        .await
        .expect("organisations")
        .len() as u64;
    assert!(people > 0);
    // A cutover that stopped under the freeze, before its verification
    // passed, granted and woke nothing: abandoning it lets writes resume.
    set_phase(store, tenant, EngineMigrationPhase::Frozen).await;
    let abandoned = migration.abandon().await.expect("abandon");
    assert_eq!(
        abandoned,
        AbandonReport {
            organisations,
            people
        }
    );
    for object in [PERSON, ORGANISATION] {
        assert!(engine
            .imported_record_ids(object)
            .await
            .expect("ids")
            .is_empty());
    }
    let state = migration.state().await.expect("state").expect("kept");
    assert_eq!(state.phase, EngineMigrationPhase::Legacy);
    assert_eq!(state.checkpoint, json!({}));
    assert_eq!(
        migration.abandon().await.expect("again"),
        AbandonReport::default(),
        "nothing left to remove"
    );
    // The fields stay, so copying again reuses them.
    let fields_before = engine.imported_object(PERSON).await.expect("person").fields;
    migration.copy().await.expect("copy again");
    assert_eq!(
        engine
            .imported_object(PERSON)
            .await
            .expect("person")
            .fields
            .len(),
        fields_before.len()
    );
    assert!(migration.verify().await.expect("verify").passed);

    // --- Definitions Contacts changes after the copy ---------------------
    let change =
        |definition: &contacts_plugin::ContactCustomFieldDefinition| UpdateCustomFieldDefinition {
            expected_version: definition.version,
            label: definition.label.clone(),
            description: definition.description.clone(),
            required: definition.required,
            unique_per_tenant: definition.unique_per_tenant,
            indexed: definition.indexed,
            options: definition.options.clone(),
            validation_schema: definition.validation_schema.clone(),
            data_classification: definition.data_classification,
            purpose: definition.purpose.clone(),
            retention_days: definition.retention_days,
            encrypted: definition.encrypted,
        };
    // A new option and label; a longer minimum, no maximum, and unique;
    // a limit taken away.
    let level = &defined["level__c"];
    let mut input = change(level);
    input.label = "Tier level".into();
    input.options.push("platinum".into());
    service
        .update_definition(level.id, input, context())
        .await
        .expect("level");
    let badge = &defined["badge__c"];
    let mut input = change(badge);
    input.validation_schema = json!({"min_length": 4});
    input.unique_per_tenant = true;
    input.purpose = Some("Membership cards".into());
    service
        .update_definition(badge.id, input, context())
        .await
        .expect("badge");
    let score = &defined["score__c"];
    let mut input = change(score);
    input.validation_schema = json!({"minimum": 0});
    service
        .update_definition(score.id, input, context())
        .await
        .expect("score");
    // A value only the new option allows.
    let bea_now = service.get_person(&bea.public_id).await.expect("bea");
    service
        .update_person(
            &bea.public_id,
            UpdatePerson {
                expected_version: bea_now.version,
                full_name: bea_now.full_name.clone(),
                email: None,
                telephone: None,
                organisation_id: None,
                tags: Vec::new(),
                custom_fields: BTreeMap::from([
                    ("badge__c".to_owned(), json!("  B-200 ")),
                    ("level__c".to_owned(), json!("platinum")),
                ]),
            },
            context(),
        )
        .await
        .expect("platinum");
    let behind = migration.verify().await.expect("verify");
    assert!(!behind.passed);
    let differences: BTreeMap<&str, Vec<&str>> = behind
        .fields
        .iter()
        .map(|difference| (difference.definition.as_str(), difference.differs.clone()))
        .collect();
    assert_eq!(
        differences,
        BTreeMap::from([
            (
                "badge__c",
                vec!["unique", "indexed", "max_length", "governance", "rules"]
            ),
            ("level__c", vec!["label", "options"]),
            ("score__c", vec!["rules"]),
        ])
    );
    let caught = migration.catch_up().await.expect("catch up");
    let mut updated = caught.fields_updated.clone();
    updated.sort();
    assert_eq!(updated, vec!["badge__c", "level__c", "score__c"]);
    assert!(caught.fields_added.is_empty());
    assert_eq!(caught.passes[0].people.replaced, 1, "Bea's platinum");
    let verified = migration.verify().await.expect("verify");
    assert!(verified.passed, "{:?}", verified.fields);
    let rules: Vec<String> = engine
        .imported_validation_rules(PERSON)
        .await
        .expect("rules")
        .into_iter()
        .map(|rule| rule.name)
        .filter(|name| name.starts_with("badge_") || name.starts_with("score_"))
        .collect();
    assert_eq!(rules.len(), 2, "{rules:?}");
    assert!(rules.contains(&"badge_min_length".to_owned()));
    assert!(rules.contains(&"score_minimum".to_owned()));
    let again = migration.catch_up().await.expect("again");
    assert!(again.fields_updated.is_empty(), "applied once");

    // --- Uniqueness given up, then back once the duplicates are gone -----
    let badge_now = service.get_definition(badge.id).await.expect("badge");
    let mut input = change(&badge_now);
    input.unique_per_tenant = false;
    service
        .update_definition(badge.id, input, context())
        .await
        .expect("not unique");
    let badge_value = |value: &str, version: i64| UpdatePerson {
        expected_version: version,
        full_name: "Bea Spaced".into(),
        email: None,
        telephone: None,
        organisation_id: None,
        tags: Vec::new(),
        custom_fields: BTreeMap::from([
            ("badge__c".to_owned(), json!(value)),
            ("level__c".to_owned(), json!("platinum")),
        ]),
    };
    let bea_now = service.get_person(&bea.public_id).await.expect("bea");
    let bea_now = service
        .update_person(
            &bea.public_id,
            badge_value("B-100", bea_now.version),
            context(),
        )
        .await
        .expect("Ada's badge");
    // Loosened before the records move, so the duplicate is copied, and
    // the index the uniqueness kept goes with it.
    migration.catch_up().await.expect("loosened");
    let verified = migration.verify().await.expect("verify");
    assert!(verified.passed, "{:?}", verified.fields);
    // Contacts resolves the duplicate and asks for uniqueness again, while
    // the engine's copy still holds it.
    service
        .update_person(
            &bea.public_id,
            badge_value("  B-300 ", bea_now.version),
            context(),
        )
        .await
        .expect("a badge of her own");
    let badge_now = service.get_definition(badge.id).await.expect("badge");
    let mut input = change(&badge_now);
    input.unique_per_tenant = true;
    service
        .update_definition(badge.id, input, context())
        .await
        .expect("unique again");
    let tightened = migration
        .catch_up()
        .await
        .expect("tightened once the records caught up");
    assert!(tightened.fields_updated.contains(&"badge__c".to_owned()));
    let verified = migration.verify().await.expect("verify");
    assert!(verified.passed, "{:?}", verified.fields);
    // A cutover whose verification passed under the freeze keeps the copy.
    {
        let state = migration.state().await.expect("state").expect("kept");
        let mut verified = state.checkpoint.clone();
        verified["cutover_verified"] = json!(true);
        let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
        tx.save_engine_migration(
            tenant,
            &EngineMigration {
                phase: EngineMigrationPhase::Frozen,
                checkpoint: verified,
                ..state.clone()
            },
            Some(state.version),
        )
        .await
        .expect("frozen");
        tx.commit().await.expect("commit");
        assert!(matches!(
            migration.abandon().await,
            Err(MigrationError::Phase(EngineMigrationPhase::Frozen))
        ));
        let frozen = migration.state().await.expect("state").expect("kept");
        let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
        tx.save_engine_migration(tenant, &state, Some(frozen.version))
            .await
            .expect("back to copied");
        tx.commit().await.expect("commit");
    }

    // --- On the engine ---------------------------------------------------
    let installer = ObjectService::new(
        objects.clone(),
        ObjectCaller::plugin_installer(tenant, member, "platform.contacts"),
    );
    installer
        .wake_plugin_objects(
            "platform.contacts",
            &[PERSON, ORGANISATION],
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("wake");
    let admin = ObjectService::new(
        objects.clone(),
        ObjectCaller::new(
            tenant,
            member,
            [
                OBJECTS_MANAGE_PERMISSION,
                RECORDS_MODIFY_ALL_PERMISSION,
                "loyalty.fields",
                // The copy keeps Contacts' custom-field read permissions
                // (ADR 0035 §4).
                PEOPLE_CUSTOM_FIELDS_READ_PERMISSION,
                ORGANISATIONS_CUSTOM_FIELDS_READ_PERMISSION,
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            Vec::new(),
        ),
    );
    let (person_object, _) = admin.describe(PERSON).await.expect("person");
    let field = |name: &str| {
        person_object
            .field(name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    assert_eq!(
        field("custom:badge").id,
        defined["badge__c"].id,
        "the definition's id"
    );
    // Its declared maximum was taken away after the copy: the default.
    assert_eq!(field("custom:badge").max_length, Some(255));
    assert!(field("custom:badge").unique, "made unique after the copy");
    assert_eq!(field("custom:level").label, "Tier level");
    assert_eq!(field("custom:score").scale, Some(2), "scale from the data");
    assert!(field("custom:old_code").read_only);
    assert_eq!(
        field("custom:badge").governance.purpose.as_deref(),
        Some("Membership cards"),
        "changed after the copy"
    );
    let read = admin
        .get_record(PERSON, &ada.public_id, false)
        .await
        .expect("ada");
    for (name, value) in [
        ("custom:badge", json!("B-100")),
        ("custom:score", json!(7.25)),
        ("custom:level", json!("gold")),
        ("custom:profile", json!("{\"since\":2020}")),
        ("custom:old_code", json!("X1")),
        ("example.loyalty:tier", json!("gold")),
    ] {
        assert_eq!(read.values[name], value, "{name}");
    }
    let spaced = admin
        .get_record(PERSON, &bea.public_id, false)
        .await
        .expect("bea");
    assert_eq!(spaced.values["custom:badge"], json!("B-300"), "trimmed");
    // What Contacts enforced, the engine does: the frozen field stays as it
    // was, and the limits a field cannot hold are rules.
    let body = |value: serde_json::Value| value.as_object().cloned().expect("body");
    assert!(matches!(
        admin
            .update_record(
                PERSON,
                &read.public_id,
                read.version,
                &body(json!({"custom:old_code": "X2"})),
                MutationContext::new(Uuid::now_v7()),
            )
            .await,
        Err(ObjectError::Refused(code, _)) if code == FIELD_NOT_WRITABLE
    ));
    let too_short = admin
        .update_record(
            PERSON,
            &read.public_id,
            read.version,
            &body(json!({"custom:badge": "AB"})),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect_err("a badge too short");
    assert!(
        format!("{too_short:?}").contains("records.validation_rule"),
        "{too_short:?}"
    );

    // --- Custom fields and other plugins' values, read from the engine ----
    {
        let state = migration.state().await.expect("state").expect("kept");
        let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
        tx.save_engine_migration(
            tenant,
            &EngineMigration {
                phase: EngineMigrationPhase::Engine,
                // From now: the engine-events consumer publishes what changes.
                cutover_at: Some(Utc::now()),
                ..state.clone()
            },
            Some(state.version),
        )
        .await
        .expect("as a cutover will");
        tx.commit().await.expect("commit");
    }
    assert!(
        contacts_plugin::engine::engine_serves(store.as_ref(), tenant)
            .await
            .expect("phase")
    );
    let json_fields = contacts_plugin::engine::Definitions::load(&admin, tenant)
        .await
        .expect("the engine serves it");
    assert_eq!(
        json_fields.json_fields(PERSON),
        BTreeSet::from(["custom:profile".to_owned()]),
        "from the json definition"
    );
    // Each definition reads back from its engine field as Contacts has it:
    // the v1 type, schema and disabled state from the field's settings,
    // the rest from the field itself.
    let shape = |definition: &contacts_plugin::ContactCustomFieldDefinition| {
        json!({
            "id": definition.id,
            "api_name": definition.api_name,
            "label": definition.label,
            "description": definition.description,
            "field_type": definition.field_type,
            "required": definition.required,
            "unique": definition.unique_per_tenant,
            "indexed": definition.indexed,
            "options": definition.options,
            "validation_schema": definition.validation_schema,
            "classification": definition.data_classification,
            "purpose": definition.purpose,
            "retention_days": definition.retention_days,
            "encrypted": definition.encrypted,
            "disabled_at": definition.disabled_at.map(micros),
            "archived_at": definition.archived_at.map(micros),
        })
    };
    for (target, object) in [
        (ContactCustomFieldTarget::Person, PERSON),
        (ContactCustomFieldTarget::Organisation, ORGANISATION),
    ] {
        let mut kept: Vec<_> = service
            .list_definitions(target)
            .await
            .expect("Contacts' definitions")
            .iter()
            .map(shape)
            .collect();
        let mut read: Vec<_> = json_fields.of(object).iter().map(shape).collect();
        kept.sort_by_key(|value| value["api_name"].to_string());
        read.sort_by_key(|value| value["api_name"].to_string());
        assert_eq!(read, kept, "{object}'s definitions read from the engine");
    }
    // --- The definition routes, served by the engine ------------------------
    let as_member = |objects_caller: ObjectCaller| {
        contacts_plugin::engine::EngineContacts::new(
            ObjectService::new(objects.clone(), objects_caller),
            tenant,
            json_fields.clone(),
        )
    };
    let administrator = as_member(ObjectCaller::new(
        tenant,
        member,
        [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        Vec::new(),
    ));
    let listed = administrator
        .list_definitions(ContactCustomFieldTarget::Person)
        .await
        .expect("an administrator lists them");
    let names: Vec<_> = listed.iter().map(|d| d.api_name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "by API name, as v1 lists them");
    let badge = listed
        .iter()
        .find(|definition| definition.api_name == "badge__c")
        .expect("badge");
    assert_eq!(
        administrator
            .get_definition(badge.id)
            .await
            .expect("by id")
            .api_name,
        "badge__c"
    );
    assert!(matches!(
        administrator.get_definition(Uuid::now_v7()).await,
        Err(ContactsError::NotFound)
    ));
    // A member who customises Person only, through a role (G10), and
    // reads its records: the definitions need both.
    let role = Uuid::now_v7();
    admin
        .set_object_permission(
            PERSON,
            role,
            AccessFlags {
                read: true,
                customise: true,
                ..AccessFlags::default()
            },
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("grant customise");
    let customiser = as_member(ObjectCaller::new(
        tenant,
        member,
        BTreeSet::new(),
        vec![role],
    ));
    assert_eq!(
        customiser
            .list_definitions(ContactCustomFieldTarget::Person)
            .await
            .expect("Person's")
            .len(),
        listed.len()
    );
    assert!(matches!(
        customiser
            .list_definitions(ContactCustomFieldTarget::Organisation)
            .await,
        Err(ContactsError::PermissionDenied)
    ));
    let org_profile = json_fields
        .of(ORGANISATION)
        .iter()
        .find(|definition| definition.api_name == "profile__c")
        .expect("the organisation's profile");
    assert!(
        matches!(
            customiser.get_definition(org_profile.id).await,
            Err(ContactsError::NotFound)
        ),
        "out of sight on an object they do not customise"
    );
    assert_eq!(
        customiser
            .get_definition(badge.id)
            .await
            .expect("Person's")
            .id,
        badge.id
    );
    // Customising without reading the records shows no definitions.
    let blind_role = Uuid::now_v7();
    admin
        .set_object_permission(
            PERSON,
            blind_role,
            AccessFlags {
                customise: true,
                ..AccessFlags::default()
            },
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("customise alone");
    let blind = as_member(ObjectCaller::new(
        tenant,
        member,
        BTreeSet::new(),
        vec![blind_role],
    ));
    for result in [
        blind
            .list_definitions(ContactCustomFieldTarget::Person)
            .await
            .map(|_| ()),
        blind.get_definition(badge.id).await.map(|_| ()),
    ] {
        assert!(
            matches!(result, Err(ContactsError::PermissionDenied)),
            "customise without record read: {result:?}"
        );
    }
    // A member who customises neither, even one who reads records.
    let reader_role = Uuid::now_v7();
    admin
        .set_object_permission(
            PERSON,
            reader_role,
            AccessFlags {
                read: true,
                edit: true,
                ..AccessFlags::default()
            },
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("grant read");
    let reader = as_member(ObjectCaller::new(
        tenant,
        member,
        BTreeSet::new(),
        vec![reader_role],
    ));
    for result in [
        reader
            .list_definitions(ContactCustomFieldTarget::Person)
            .await
            .map(|_| ()),
        reader.get_definition(badge.id).await.map(|_| ()),
    ] {
        assert!(matches!(result, Err(ContactsError::PermissionDenied)));
    }
    // --- The definition writes, served by the engine ------------------------
    // Each request loads the definitions as they are, through Contacts'
    // routes, which may keep Contacts' settings on its objects' fields.
    let writer = |objects_caller: ObjectCaller| {
        let objects = objects.clone();
        async move {
            let engine =
                ObjectService::new(objects, objects_caller).through_plugin("platform.contacts");
            let definitions = contacts_plugin::engine::Definitions::load(&engine, tenant)
                .await
                .expect("definitions");
            contacts_plugin::engine::EngineContacts::new(engine, tenant, definitions)
        }
    };
    let as_customiser = || ObjectCaller::new(tenant, member, BTreeSet::new(), vec![role]);
    let rules_of = |name: &'static str| {
        let admin = admin.clone();
        async move {
            let mut found: Vec<(String, String)> = admin
                .validation_rules(PERSON)
                .await
                .expect("rules")
                .into_iter()
                .filter(|rule| rule.error_field.as_deref() == Some(name))
                .map(|rule| (rule.name, rule.condition))
                .collect();
            found.sort();
            found
        }
    };
    let field_of = |name: &'static str| {
        let admin = admin.clone();
        async move {
            let (person, _) = admin.describe(PERSON).await.expect("person");
            person.field(name).cloned().expect("the field")
        }
    };
    // A customiser of Person creates one under the engine's rules alone.
    let score = writer(as_customiser())
        .await
        .create_definition(
            definition(
                "visits__c",
                ContactCustomFieldType::Number,
                json!({"minimum": 0, "maximum": 10}),
            ),
            context(),
        )
        .await
        .expect("a customiser creates a definition");
    assert_eq!(
        (score.api_name.as_str(), score.field_type),
        ("visits__c", ContactCustomFieldType::Number)
    );
    assert_eq!(
        score.validation_schema,
        json!({"minimum": 0, "maximum": 10})
    );
    let field = field_of("custom:visits").await;
    assert_eq!(field.id, score.id, "the definition is its field");
    assert_eq!(field.version, score.version);
    assert_eq!(
        field.read_permission, None,
        "no read permission, as any field a customiser adds"
    );
    assert_eq!(
        rules_of("custom:visits").await,
        vec![
            (
                "visits_maximum".to_owned(),
                "AND(NOT(ISBLANK(custom:visits)), custom:visits > 10)".to_owned()
            ),
            (
                "visits_minimum".to_owned(),
                "AND(NOT(ISBLANK(custom:visits)), custom:visits < 0)".to_owned()
            ),
        ],
        "its limits guard the field from the start"
    );
    // Reads back the same through the definition routes.
    assert_eq!(
        writer(as_customiser())
            .await
            .get_definition(score.id)
            .await
            .expect("by id")
            .version,
        score.version
    );
    // Only through Contacts' routes may its settings be kept.
    assert!(matches!(
        as_member(as_customiser())
            .create_definition(
                definition("note_two__c", ContactCustomFieldType::Text, json!({})),
                context(),
            )
            .await,
        Err(ContactsError::PermissionDenied)
    ));
    // Not on an object the member does not customise, nor by a reader, nor
    // by a customiser who cannot read the records.
    let mut elsewhere = definition("tier__c", ContactCustomFieldType::Number, json!({}));
    elsewhere.applies_to = ContactCustomFieldTarget::Organisation;
    for (who, input) in [
        (as_customiser(), elsewhere),
        (
            ObjectCaller::new(tenant, member, BTreeSet::new(), vec![reader_role]),
            definition("tier__c", ContactCustomFieldType::Number, json!({})),
        ),
        (
            ObjectCaller::new(tenant, member, BTreeSet::new(), vec![blind_role]),
            definition("tier__c", ContactCustomFieldType::Number, json!({})),
        ),
    ] {
        let refused = writer(who).await.create_definition(input, context()).await;
        assert!(
            matches!(refused, Err(ContactsError::PermissionDenied)),
            "{refused:?}"
        );
    }
    let (described, _) = admin.describe(PERSON).await.expect("person");
    assert!(described.field("custom:tier").is_none());
    // A name already taken is v1's conflict.
    match writer(as_customiser())
        .await
        .create_definition(
            definition("visits__c", ContactCustomFieldType::Number, json!({})),
            context(),
        )
        .await
    {
        Err(ContactsError::Validation(issues)) => assert!(issues
            .iter()
            .any(|issue| issue.code == "custom_field.api_name_conflict")),
        other => panic!("expected the name's conflict, got {other:?}"),
    }
    // v1's own checks come first.
    assert!(matches!(
        writer(as_customiser())
            .await
            .create_definition(
                definition("bad", ContactCustomFieldType::Number, json!({})),
                context(),
            )
            .await,
        Err(ContactsError::Validation(_))
    ));

    // Changing it changes its field and rules together.
    let update = |definition: &contacts_plugin::ContactCustomFieldDefinition| {
        contacts_plugin::UpdateCustomFieldDefinition {
            expected_version: definition.version,
            label: definition.label.clone(),
            description: definition.description.clone(),
            required: definition.required,
            unique_per_tenant: definition.unique_per_tenant,
            indexed: definition.indexed,
            options: definition.options.clone(),
            validation_schema: definition.validation_schema.clone(),
            data_classification: definition.data_classification,
            purpose: definition.purpose.clone(),
            retention_days: definition.retention_days,
            encrypted: definition.encrypted,
        }
    };
    let mut change = update(&score);
    change.label = "Visit score".into();
    change.validation_schema = json!({"minimum": 1});
    let changed = writer(as_customiser())
        .await
        .update_definition(score.id, change, context())
        .await
        .expect("change it");
    assert_eq!(changed.label, "Visit score");
    assert_eq!(changed.validation_schema, json!({"minimum": 1}));
    assert!(changed.version > score.version);
    assert_eq!(
        rules_of("custom:visits").await,
        vec![(
            "visits_minimum".to_owned(),
            "AND(NOT(ISBLANK(custom:visits)), custom:visits < 1)".to_owned()
        )],
        "the limit it lost has no rule left"
    );
    let stale = writer(as_customiser())
        .await
        .update_definition(score.id, update(&score), context())
        .await;
    assert!(
        matches!(stale, Err(ContactsError::VersionConflict)),
        "{stale:?}"
    );
    let mut unique = update(&changed);
    unique.unique_per_tenant = true;
    match writer(as_customiser())
        .await
        .update_definition(score.id, unique, context())
        .await
    {
        Err(ContactsError::Validation(issues)) => assert!(issues
            .iter()
            .any(|issue| issue.code == "custom_field.unique_unchangeable")),
        other => panic!("expected uniqueness to stay, got {other:?}"),
    }
    // A text field keeps the engine's text limit.
    let code = writer(as_customiser())
        .await
        .create_definition(
            definition(
                "ref__c",
                ContactCustomFieldType::Text,
                json!({"max_length": 20}),
            ),
            context(),
        )
        .await
        .expect("a text field");
    let mut longer = update(&code);
    longer.validation_schema = json!({"max_length": 400});
    match writer(as_customiser())
        .await
        .update_definition(code.id, longer, context())
        .await
    {
        Err(ContactsError::Validation(issues)) => assert!(issues
            .iter()
            .any(|issue| issue.code == "custom_field.max_length_invalid")),
        other => panic!("expected the text limit, got {other:?}"),
    }
    let mut shorter = update(&code);
    shorter.validation_schema = json!({"max_length": 12});
    let code = writer(as_customiser())
        .await
        .update_definition(code.id, shorter, context())
        .await
        .expect("a shorter limit");
    assert_eq!(field_of("custom:ref").await.max_length, Some(12));
    // Taking the limit away leaves the type's own.
    let mut unlimited = update(&code);
    unlimited.validation_schema = json!({});
    let code = writer(as_customiser())
        .await
        .update_definition(code.id, unlimited, context())
        .await
        .expect("no limit");
    assert_eq!(code.validation_schema, json!({}));
    assert_eq!(
        field_of("custom:ref").await.max_length,
        Some(platform_objects::values::TEXT_LIMIT)
    );

    // Disabling keeps its values and drops its rules; archiving ends it.
    let disabled = writer(as_customiser())
        .await
        .disable_definition(score.id, changed.version, context())
        .await
        .expect("disable");
    assert!(disabled.disabled_at.is_some() && disabled.archived_at.is_none());
    assert!(field_of("custom:visits").await.read_only);
    assert!(rules_of("custom:visits").await.is_empty());
    let archived = writer(as_customiser())
        .await
        .archive_definition(score.id, disabled.version, context())
        .await
        .expect("archive");
    assert!(archived.archived_at.is_some());
    assert_eq!(
        archived.disabled_at, disabled.disabled_at,
        "disabled when it was"
    );
    for refused in [
        writer(as_customiser())
            .await
            .update_definition(score.id, update(&archived), context())
            .await,
        writer(as_customiser())
            .await
            .archive_definition(score.id, archived.version, context())
            .await,
    ] {
        assert!(
            matches!(refused, Err(ContactsError::VersionConflict)),
            "an archived definition stays as it is: {refused:?}"
        );
    }
    // Each change made the v1 event the typed store would have published,
    // and only those: a refused change published nothing.
    if let Some(translate) = translate {
        let published = translate(tenant).await;
        let of_score: Vec<(String, i64)> = published
            .iter()
            .filter(|(_, payload, _)| payload["entity_id"] == json!(score.id))
            .map(|(kind, payload, _)| {
                assert_eq!(payload["applies_to"], json!("person"), "{payload}");
                (kind.clone(), payload["version"].as_i64().expect("version"))
            })
            .collect();
        assert_eq!(
            of_score,
            vec![
                (
                    "platform.contacts.custom-field-definition-created.v1".to_owned(),
                    score.version
                ),
                (
                    "platform.contacts.custom-field-definition-updated.v1".to_owned(),
                    changed.version
                ),
                (
                    "platform.contacts.custom-field-definition-disabled.v1".to_owned(),
                    disabled.version
                ),
                (
                    "platform.contacts.custom-field-definition-archived.v1".to_owned(),
                    archived.version
                ),
            ]
        );
        // Fields copied before the cutover were the typed store's to announce.
        let copied = json!(field_of("custom:profile").await.id);
        assert!(published
            .iter()
            .all(|(_, payload, _)| payload["entity_id"] != copied));
    }
    // A reader cannot retire one.
    assert!(matches!(
        writer(ObjectCaller::new(
            tenant,
            member,
            BTreeSet::new(),
            vec![reader_role]
        ))
        .await
        .disable_definition(code.id, code.version, context())
        .await,
        Err(ContactsError::PermissionDenied)
    ));
    assert!(
        json_fields.json_fields(ORGANISATION).is_empty(),
        "an organisation's field of the same name is text"
    );
    let engine_reads =
        contacts_plugin::engine::EngineContacts::new(admin.clone(), tenant, json_fields);
    let from_contacts = service
        .read_person(&ada.public_id, false)
        .await
        .expect("ada");
    let from_engine = engine_reads
        .read_person(&ada.public_id, false)
        .await
        .expect("ada");
    assert_eq!(from_engine.custom_fields, from_contacts.custom_fields);
    assert_eq!(
        from_engine.custom_fields["profile__c"],
        json!({"since": 2020}),
        "JSON again, not its text"
    );
    assert_eq!(from_engine.extensions, from_contacts.extensions);
    assert_eq!(
        from_engine.extensions["example.loyalty"]["tier"],
        json!("gold")
    );
    // Bea's badge is as the engine stores text: trimmed.
    let bea_engine = engine_reads
        .read_person(&bea.public_id, false)
        .await
        .expect("bea");
    assert_eq!(bea_engine.custom_fields["badge__c"], json!("B-300"));
    // The extension filter works on the engine's index of the field.
    let filter = catalog
        .validate_filter(
            contacts_plugin::PERSON_RESOURCE,
            "example.loyalty.tier",
            "gold",
            &|_: &str, _: &str| true,
        )
        .expect("filter");
    let request = ListRequest {
        extension_filter: Some(filter),
        ..ListRequest::default()
    };
    let ids = |page: contacts_plugin::Page<Person>| {
        page.data
            .into_iter()
            .map(|person| person.public_id)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(engine_reads
            .list_people(request.clone())
            .await
            .expect("engine")),
        ids(service.list_people(request).await.expect("contacts")),
    );
    assert_eq!(
        ids(engine_reads
            .list_people(ListRequest {
                extension_filter: Some(
                    catalog
                        .validate_filter(
                            contacts_plugin::PERSON_RESOURCE,
                            "example.loyalty.tier",
                            "gold",
                            &|_: &str, _: &str| true,
                        )
                        .expect("filter"),
                ),
                ..ListRequest::default()
            })
            .await
            .expect("engine")),
        vec![ada.public_id.clone()]
    );
    // A date extension filters as a date.
    let joined = ListRequest {
        extension_filter: Some(
            catalog
                .validate_filter(
                    contacts_plugin::PERSON_RESOURCE,
                    "example.loyalty.joined",
                    "2021-05-01",
                    &|_: &str, _: &str| true,
                )
                .expect("filter"),
        ),
        ..ListRequest::default()
    };
    let by_date = ids(engine_reads
        .list_people(joined.clone())
        .await
        .expect("a date filter"));
    assert_eq!(by_date, vec![ada.public_id.clone()]);
    assert_eq!(
        by_date,
        ids(service.list_people(joined).await.expect("contacts"))
    );
    // The organisation's text stays text: only the person's field is JSON.
    let truthy_engine = engine_reads
        .read_organisation(&truthy.public_id, false)
        .await
        .expect("truthy");
    assert_eq!(truthy_engine.custom_fields["profile__c"], json!("true"));

    // --- Custom fields and other plugins' values, written to the engine ---
    let silver = catalog
        .validate_patch(
            contacts_plugin::PERSON_RESOURCE,
            &BTreeMap::from([("example.loyalty.tier".to_owned(), json!("silver"))]),
            &|_: &str, _: &str| true,
        )
        .expect("patch");
    let mut grace = person("Grace Hopper", None);
    grace.custom_fields = BTreeMap::from([
        ("badge__c".to_owned(), json!("G-500")),
        ("profile__c".to_owned(), json!({"rank": "admiral"})),
        ("level__c".to_owned(), json!("gold")),
    ]);
    let grace = engine_reads
        .create_person(grace, Some(&silver), context())
        .await
        .expect("custom and extension values through the engine");
    assert_eq!(
        grace.custom_fields["profile__c"],
        json!({"rank": "admiral"}),
        "JSON again, not its text"
    );
    assert_eq!(grace.extensions["example.loyalty"]["tier"], json!("silver"));
    let stored = admin
        .get_record(PERSON, &grace.public_id, false)
        .await
        .expect("on the engine");
    assert_eq!(
        stored.values["custom:profile"],
        json!("{\"rank\":\"admiral\"}"),
        "the engine keeps the JSON's text (G13)"
    );
    assert_eq!(stored.values["example.loyalty:tier"], json!("silver"));
    // A whole-record update clears an active field it leaves out, while a
    // disabled one keeps its value, as v1 does.
    let ada_now = engine_reads
        .read_person(&ada.public_id, false)
        .await
        .expect("ada");
    assert_eq!(ada_now.custom_fields["old_code__c"], json!("X1"));
    let put = |version: i64, custom: BTreeMap<String, serde_json::Value>| UpdatePerson {
        expected_version: version,
        full_name: ada_now.full_name.clone(),
        email: None,
        telephone: None,
        organisation_id: None,
        tags: Vec::new(),
        custom_fields: custom,
    };
    let cleared = engine_reads
        .update_person(
            &ada.public_id,
            put(
                ada_now.version,
                BTreeMap::from([("level__c".to_owned(), json!("gold"))]),
            ),
            None,
            context(),
        )
        .await
        .expect("a whole-record update");
    assert!(!cleared.custom_fields.contains_key("badge__c"), "cleared");
    assert_eq!(cleared.custom_fields["old_code__c"], json!("X1"), "kept");
    assert_eq!(
        cleared.extensions["example.loyalty"]["tier"],
        json!("gold"),
        "extension values are left as they were"
    );
    // A disabled field takes no new value, with v1's code.
    let inactive = engine_reads
        .update_person(
            &ada.public_id,
            put(
                cleared.version,
                BTreeMap::from([("old_code__c".to_owned(), json!("X2"))]),
            ),
            None,
            context(),
        )
        .await
        .expect_err("a disabled field");
    assert!(
        matches!(&inactive, ContactsError::Validation(issues)
            if issues.iter().any(|issue| issue.code == "custom_field.inactive")),
        "{inactive:?}"
    );
    // A unique value another person has: v1's code.
    let mut twin = person("Twin Badge", None);
    twin.custom_fields = BTreeMap::from([("badge__c".to_owned(), json!("G-500"))]);
    let duplicate = engine_reads
        .create_person(twin, None, context())
        .await
        .expect_err("a duplicate badge");
    assert!(
        matches!(&duplicate, ContactsError::Validation(issues)
            if issues.iter().any(|issue| issue.code == "custom_field.not_unique")),
        "{duplicate:?}"
    );
    // Extension values alone, as PATCH .../extensions writes them.
    let tiered = engine_reads
        .update_person_extensions(&grace.public_id, grace.version, &silver, context())
        .await
        .expect("unchanged values write nothing new");
    assert_eq!(
        tiered.extensions["example.loyalty"]["tier"],
        json!("silver")
    );
}

/// Projects the workspace's Contacts events into the activity timeline, as
/// the worker does: each through the timeline consumer, with its inbox
/// marker. Stores without the worker pass `None`.
/// The workspace's audit entries with an action, read from its store:
/// each one's actor and metadata.
pub type Audits = Arc<
    dyn Fn(
            Uuid,
            &'static str,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Vec<(Option<Uuid>, serde_json::Value)>> + Send>,
        > + Send
        + Sync,
>;

pub type Project = Option<
    Arc<
        dyn Fn(Uuid) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
            + Send
            + Sync,
    >,
>;

async fn set_phase(store: &Arc<dyn ContactsStore>, tenant: Uuid, phase: EngineMigrationPhase) {
    let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
    let state = tx
        .engine_migration(tenant)
        .await
        .expect("state")
        .expect("started");
    tx.save_engine_migration(
        tenant,
        &EngineMigration {
            phase,
            ..state.clone()
        },
        Some(state.version),
    )
    .await
    .expect("phase");
    tx.commit().await.expect("commit");
}

async fn phase(migration: &Migration) -> EngineMigrationPhase {
    migration
        .state()
        .await
        .expect("state")
        .expect("started")
        .phase
}

/// Cutting a workspace over (ADR 0035 §2, step 4): refused before the
/// copy; a cutover that cannot finish lets writes resume; one stopped
/// after the freeze resumes; then the engine serves the workspace, with
/// roles holding the object permissions their Contacts permissions map to.
pub async fn cutover(
    store: Arc<dyn ContactsStore>,
    objects: Arc<dyn ObjectStore>,
    tenant: Uuid,
    project: Project,
) {
    let member = Uuid::now_v7();
    install(&objects, tenant, member).await;
    install_activities(&objects, tenant, member).await;
    let service = contacts(&store, tenant, member);
    service
        .create_definition(
            definition("badge__c", ContactCustomFieldType::Text, json!({})),
            context(),
        )
        .await
        .expect("a person's custom field");
    let mut org_note = definition("note__c", ContactCustomFieldType::Text, json!({}));
    org_note.applies_to = ContactCustomFieldTarget::Organisation;
    service
        .create_definition(org_note, context())
        .await
        .expect("an organisation's custom field");
    let acme = service
        .create_organisation(organisation("Acme"), context())
        .await
        .expect("acme");
    let mut ada = person("Ada Lovelace", Some(&acme.public_id));
    ada.custom_fields = BTreeMap::from([("badge__c".to_owned(), json!("A-1"))]);
    let ada = service.create_person(ada, context()).await.expect("ada");
    let bob = service
        .create_person(person("Bob Binned", None), context())
        .await
        .expect("bob");

    let (reader, writer, customiser, other) = (
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
    );
    let roles: BTreeMap<Uuid, BTreeSet<String>> = [
        (reader, vec![PEOPLE_READ_PERMISSION]),
        (
            writer,
            vec![PEOPLE_WRITE_PERMISSION, ORGANISATIONS_READ_PERMISSION],
        ),
        (customiser, vec![SETTINGS_MANAGE_PERMISSION]),
        (other, vec!["platform.plugins.manage"]),
    ]
    .into_iter()
    .map(|(role, held)| (role, held.into_iter().map(str::to_owned).collect()))
    .collect();
    let migration = Migration::new(
        store.clone(),
        objects.clone(),
        tenant,
        member,
        BTreeSet::from([member]),
    )
    .with_activity_wait(std::time::Duration::from_millis(300));

    // --- Nothing to cut over before the copy -----------------------------
    assert!(matches!(
        migration.cutover(&roles).await,
        Err(MigrationError::Phase(EngineMigrationPhase::Legacy))
    ));
    if let Some(project) = &project {
        project(tenant).await;
    }
    migration.copy().await.expect("copy");

    // A change after the copy, for the final pass to bring over.
    let edit = |person: &Person, name: &str, telephone: Option<&str>| UpdatePerson {
        expected_version: person.version,
        full_name: name.into(),
        email: None,
        telephone: telephone.map(str::to_owned),
        organisation_id: Some(acme.public_id.clone()),
        tags: Vec::new(),
        custom_fields: BTreeMap::from([("badge__c".to_owned(), json!("A-1"))]),
    };
    let ada = service
        .update_person(&ada.public_id, edit(&ada, "Ada King", None), context())
        .await
        .expect("renamed after the copy");
    // And a deletion, which the activity timeline records too.
    service
        .delete_person(&bob.public_id, bob.version, context())
        .await
        .expect("deleted after the copy");

    // --- The activity timeline behind: writes resume ---------------------
    if let Some(project) = &project {
        // Not projected yet, so the copy would lack it.
        match migration.cutover(&roles).await {
            Err(MigrationError::ActivityBehind(pending)) => assert!(pending >= 1, "{pending}"),
            other => panic!("waits for the activity timeline: {other:?}"),
        }
        assert_eq!(phase(&migration).await, EngineMigrationPhase::Copied);
        project(tenant).await;
    }

    // --- A value the engine refuses: writes resume so it can be fixed ----
    let ada = service
        .update_person(
            &ada.public_id,
            edit(&ada, "Ada King", Some("ext twelve")),
            context(),
        )
        .await
        .expect("a telephone Contacts never checked");
    if let Some(project) = &project {
        project(tenant).await;
    }
    let refused = migration.cutover(&roles).await.expect_err("refused");
    assert_eq!(refused.code(), MIGRATION_REFUSED, "{refused:?}");
    assert_eq!(phase(&migration).await, EngineMigrationPhase::Copied);
    let ada = service
        .update_person(
            &ada.public_id,
            edit(&ada, "Ada King", Some("+44 20 7946 0018")),
            context(),
        )
        .await
        .expect("writable again, and fixed");
    if let Some(project) = &project {
        project(tenant).await;
    }

    // --- A cutover stopped right after the freeze resumes ----------------
    set_phase(&store, tenant, EngineMigrationPhase::Frozen).await;
    assert!(matches!(
        service
            .create_person(person("Frozen Out", None), context())
            .await,
        Err(ContactsError::Migrating)
    ));
    let report = migration.cutover(&roles).await.expect("cutover");
    let final_pass = report.final_pass.as_ref().expect("a final pass");
    assert!(final_pass.settled, "{final_pass:?}");
    assert_eq!(
        final_pass.passes.last().map(PassReport::total),
        Some(0),
        "settled by a pass that changed nothing"
    );
    assert!(
        final_pass.passes[0].people.replaced >= 1,
        "the edits after the copy came over: {final_pass:?}"
    );
    assert!(report
        .verification
        .as_ref()
        .is_some_and(|verification| verification.passed));
    assert_eq!(
        report.woken,
        vec![ORGANISATION.to_owned(), PERSON.to_owned()]
    );
    // Activities' entries for people and organisations joined its fields
    // as the objects came into service (ADR 0035 §7).
    assert_eq!(joined(&report), activities_entries());

    let state = migration.state().await.expect("state").expect("kept");
    assert_eq!(state.phase, EngineMigrationPhase::Engine);
    let cutover_at = state.cutover_at.expect("a cutover time");
    assert_eq!(micros(cutover_at), micros(report.cutover_at));
    assert_eq!(
        state
            .rollback_deadline
            .map(|deadline| deadline - cutover_at),
        Some(chrono::Duration::days(ROLLBACK_WINDOW_DAYS))
    );
    // The old store takes no more writes.
    assert!(matches!(
        service
            .create_person(person("Too Late", None), context())
            .await,
        Err(ContactsError::Migrating)
    ));
    // Done once.
    assert!(matches!(
        migration.cutover(&roles).await,
        Err(MigrationError::Phase(EngineMigrationPhase::Engine))
    ));

    // --- The engine serves the records, with the roles' access ----------
    let admin = ObjectService::new(
        objects.clone(),
        ObjectCaller::new(
            tenant,
            member,
            [OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            Vec::new(),
        ),
    );
    let served = admin
        .get_record(PERSON, &ada.public_id, true)
        .await
        .expect("ada, in service");
    assert_eq!(served.name, "Ada King");
    assert_eq!(served.version, ada.version);
    // A call can be logged with her and her organisation.
    admin
        .create_record(
            "platform.activities:task",
            json!({
                "name": "Call Ada",
                "platform.activities:who": ada.public_id,
                "platform.activities:related_to": acme.public_id,
            })
            .as_object()
            .expect("an object"),
            MutationContext::new(Uuid::now_v7()),
        )
        .await
        .expect("a task about a migrated person and organisation");
    let binned = admin
        .get_record(PERSON, &bob.public_id, true)
        .await
        .expect("bob, in the recycle bin");
    assert!(binned.deleted_at.is_some(), "{binned:?}");
    let access = |permissions: &[RolePermission], role: Uuid| {
        permissions
            .iter()
            .find(|permission| permission.role_id == role)
            .map(|permission| permission.access)
            .unwrap_or_default()
    };
    let people = admin.object_permissions(PERSON).await.expect("person");
    let organisations = admin
        .object_permissions(ORGANISATION)
        .await
        .expect("organisation");
    let read = AccessFlags {
        read: true,
        ..AccessFlags::default()
    };
    let customise = AccessFlags {
        read: true,
        customise: true,
        ..AccessFlags::default()
    };
    assert_eq!(access(&people, reader), read);
    assert_eq!(access(&organisations, reader), AccessFlags::default());
    assert_eq!(access(&people, writer), AccessFlags::FULL);
    assert_eq!(access(&organisations, writer), read);
    assert_eq!(access(&people, customiser), customise);
    assert_eq!(access(&organisations, customiser), customise);
    assert_eq!(access(&people, other), AccessFlags::default());
    assert_eq!(access(&organisations, other), AccessFlags::default());
    assert_eq!(
        report.grants.len(),
        5,
        "the reader, the writer twice and the customiser twice: {:?}",
        report.grants
    );

    // A role's members reach records through it, and the custom fields
    // only with the Contacts permission that read them before.
    let as_reader = |permissions: &[&str]| {
        ObjectService::new(
            objects.clone(),
            ObjectCaller::new(
                tenant,
                member,
                permissions.iter().map(|&p| p.to_owned()).collect(),
                vec![reader],
            ),
        )
    };
    let without = as_reader(&[])
        .get_record(PERSON, &ada.public_id, true)
        .await
        .expect("the reader reads people");
    assert!(
        !without.values.contains_key("custom:badge"),
        "{:?}",
        without.values
    );
    let with = as_reader(&[PEOPLE_CUSTOM_FIELDS_READ_PERMISSION])
        .get_record(PERSON, &ada.public_id, true)
        .await
        .expect("the reader reads people");
    assert_eq!(with.values.get("custom:badge"), Some(&json!("A-1")));
    assert!(
        as_reader(&[])
            .get_record(ORGANISATION, &acme.public_id, true)
            .await
            .is_err(),
        "the reader had no organisations"
    );
    for (object, permission) in [
        (PERSON, PEOPLE_CUSTOM_FIELDS_READ_PERMISSION),
        (ORGANISATION, ORGANISATIONS_CUSTOM_FIELDS_READ_PERMISSION),
    ] {
        let (definition, _) = admin.describe(object).await.expect("described");
        let custom: Vec<_> = definition
            .fields
            .iter()
            .filter(|field| field.api_name.starts_with("custom:"))
            .collect();
        assert!(!custom.is_empty());
        for field in custom {
            assert_eq!(
                field.read_permission.as_deref(),
                Some(permission),
                "{}",
                field.api_name
            );
        }
    }
}

fn engine_field(name: &str, kind: FieldType) -> CreateField {
    CreateField {
        name: name.into(),
        label: name.replace('_', " "),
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

/// Changes the migration's checkpoint as a rollback stopped part way would
/// have left it.
async fn stop_rollback(store: &Arc<dyn ContactsStore>, tenant: Uuid, writing: bool) {
    let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
    let state = tx
        .engine_migration(tenant)
        .await
        .expect("state")
        .expect("started");
    let mut checkpoint = state.checkpoint.clone();
    checkpoint["rolling_back"] = json!(true);
    checkpoint["rollback_writing"] = json!(writing);
    tx.save_engine_migration(
        tenant,
        &EngineMigration {
            phase: EngineMigrationPhase::Frozen,
            checkpoint,
            ..state.clone()
        },
        Some(state.version),
    )
    .await
    .expect("stopped");
    tx.commit().await.expect("commit");
}

/// Rolling a workspace back after cutover (ADR 0035 §2, "Reversal"): what
/// the engine changed goes back to the Contacts store, by id and without
/// events, with the losses refused until accepted; a rollback stopped
/// before writing can be undone by the cutover, one stopped while writing
/// only finished; the window closes after 30 days.
pub async fn rollback(
    store: Arc<dyn ContactsStore>,
    objects: Arc<dyn ObjectStore>,
    tenant: Uuid,
    project: Project,
    audits: Audits,
) {
    let member = Uuid::now_v7();
    install(&objects, tenant, member).await;
    install_activities(&objects, tenant, member).await;
    let service = contacts(&store, tenant, member);
    service
        .create_definition(
            definition("badge__c", ContactCustomFieldType::Text, json!({})),
            context(),
        )
        .await
        .expect("a person's custom field");
    let acme = service
        .create_organisation(organisation("Acme"), context())
        .await
        .expect("acme");
    let mut ada = person("Ada Lovelace", Some(&acme.public_id));
    ada.custom_fields = BTreeMap::from([("badge__c".to_owned(), json!("A-1"))]);
    let ada = service.create_person(ada, context()).await.expect("ada");
    let cara = service
        .create_person(person("Cara Purged", None), context())
        .await
        .expect("cara");
    // Una is never edited after cutover, but the engine restricts one of
    // her fields and deletes another: neither value may go back.
    for api_name in ["clearance__c", "legacy__c"] {
        service
            .create_definition(
                definition(api_name, ContactCustomFieldType::Text, json!({})),
                context(),
            )
            .await
            .expect("a person's custom field");
    }
    let mut una = person("Una Touched", None);
    una.custom_fields = BTreeMap::from([
        ("clearance__c".to_owned(), json!("secret")),
        ("legacy__c".to_owned(), json!("old")),
    ]);
    let untouched = service.create_person(una, context()).await.expect("una");
    let migration = Migration::new(
        store.clone(),
        objects.clone(),
        tenant,
        member,
        BTreeSet::from([member]),
    )
    .with_activity_wait(std::time::Duration::from_millis(300));
    if let Some(project) = &project {
        project(tenant).await;
    }
    migration.copy().await.expect("copy");
    let first = migration.cutover(&BTreeMap::new()).await.expect("cutover");
    assert_eq!(joined(&first), activities_entries());

    // --- The engine serves the workspace and changes it ------------------
    let admin = ObjectService::new(
        objects.clone(),
        ObjectCaller::new(
            tenant,
            member,
            [
                OBJECTS_MANAGE_PERMISSION,
                RECORDS_MODIFY_ALL_PERMISSION,
                "hr.salary.read",
            ]
            .into_iter()
            .map(str::to_owned)
            .collect(),
            Vec::new(),
        ),
    );
    let edit = MutationContext::new(Uuid::now_v7());
    // An administrator takes people out of tasks' Who: a later cutover
    // does not put them back.
    let who = admin
        .describe("platform.activities:task")
        .await
        .expect("task")
        .0
        .field("platform.activities:who")
        .expect("who")
        .version;
    admin
        .update_field(
            "platform.activities:task",
            "platform.activities:who",
            serde_json::from_value(json!({"expected_version": who, "reference_objects": []}))
                .expect("a change"),
            edit,
        )
        .await
        .expect("removed");
    admin
        .create_field(PERSON, engine_field("nickname", FieldType::Text), edit)
        .await
        .expect("a field Contacts can hold");
    admin
        .create_field(
            ORGANISATION,
            engine_field("budget", FieldType::Currency),
            edit,
        )
        .await
        .expect("a field Contacts cannot hold");
    // A field the engine hides behind its own permission: Contacts shows
    // every custom field to whoever reads custom fields, so it cannot go
    // back without widening who sees it.
    admin
        .create_field(
            PERSON,
            CreateField {
                read_permission: Some("hr.salary.read".into()),
                ..engine_field("salary", FieldType::Number)
            },
            edit,
        )
        .await
        .expect("a restricted field");
    let field_version = |field: &'static str| {
        let admin = &admin;
        async move {
            admin
                .describe(PERSON)
                .await
                .expect("describe")
                .0
                .field(field)
                .expect("field")
                .version
        }
    };
    admin
        .update_field(
            PERSON,
            "custom:clearance",
            serde_json::from_value(json!({
                "expected_version": field_version("custom:clearance").await,
                "read_permission": "hr.salary.read",
            }))
            .expect("a change"),
            edit,
        )
        .await
        .expect("restricted on the engine");
    admin
        .delete_field(
            PERSON,
            "custom:legacy",
            field_version("custom:legacy").await,
            edit,
        )
        .await
        .expect("deleted on the engine");
    let served = admin
        .get_record(PERSON, &ada.public_id, true)
        .await
        .expect("ada");
    let renamed = admin
        .update_record(
            PERSON,
            &ada.public_id,
            served.version,
            json!({ "platform.contacts:first_name": "Ada", "platform.contacts:last_name": "Byron" })
                .as_object()
                .expect("an object"),
            edit,
        )
        .await
        .expect("renamed on the engine");
    let dan = admin
        .create_record(
            PERSON,
            json!({
                "platform.contacts:last_name": "Newcomb",
                "platform.contacts:first_name": "Dan",
                "custom:nickname": "Danny",
                "custom:salary": 5000,
            })
            .as_object()
            .expect("an object"),
            edit,
        )
        .await
        .expect("created on the engine");
    let served_acme = admin
        .get_record(ORGANISATION, &acme.public_id, true)
        .await
        .expect("acme");
    admin
        .update_record(
            ORGANISATION,
            &acme.public_id,
            served_acme.version,
            json!({ "custom:budget": 1200 })
                .as_object()
                .expect("an object"),
            edit,
        )
        .await
        .expect("a budget");
    // Created on the engine and then purged there: the highest id it
    // issued, which Contacts must never issue again.
    let pia = admin
        .create_record(
            PERSON,
            json!({
                "platform.contacts:last_name": "Gone",
                "platform.contacts:first_name": "Pia",
            })
            .as_object()
            .expect("an object"),
            edit,
        )
        .await
        .expect("created on the engine");
    // Purged on the engine: gone for good.
    let migrator = ObjectService::new(objects.clone(), ObjectCaller::migrator(tenant, member));
    migrator
        .remove_imported_records(PERSON, &[cara.id, pia.id], edit)
        .await
        .expect("purged");

    // --- Refused with the losses; nothing changes ------------------------
    match migration.rollback(false).await {
        Err(MigrationError::RollbackLossy(losses)) => assert_eq!(
            losses,
            vec![
                Loss {
                    object: ORGANISATION,
                    field: "custom:budget".into(),
                    reason: LOSS_NO_DEFINITION,
                    records: 1,
                },
                Loss {
                    object: PERSON,
                    field: "custom:clearance".into(),
                    reason: LOSS_RESTRICTED,
                    records: 1,
                },
                Loss {
                    object: PERSON,
                    field: "custom:legacy".into(),
                    reason: LOSS_NO_DEFINITION,
                    records: 1,
                },
                Loss {
                    object: PERSON,
                    field: "custom:salary".into(),
                    reason: LOSS_RESTRICTED,
                    records: 1,
                },
            ]
        ),
        other => panic!("refused with the losses: {other:?}"),
    }
    assert_eq!(phase(&migration).await, EngineMigrationPhase::Engine);
    admin
        .describe(PERSON)
        .await
        .expect("still in service after a refusal");

    // --- A rollback stopped before writing is undone by the cutover ------
    stop_rollback(&store, tenant, false).await;
    migration
        .cutover(&BTreeMap::new())
        .await
        .expect("back to the engine");
    assert_eq!(phase(&migration).await, EngineMigrationPhase::Engine);
    admin.describe(PERSON).await.expect("in service again");

    // --- One stopped while writing is only finished ----------------------
    stop_rollback(&store, tenant, true).await;
    assert!(matches!(
        migration.cutover(&BTreeMap::new()).await,
        Err(MigrationError::Phase(EngineMigrationPhase::Frozen))
    ));
    let RollbackOutcome::Reversed(report) = migration.rollback(false).await.expect("finished")
    else {
        panic!("a rollback after cutover reverses it");
    };
    assert_eq!(
        report.slept,
        vec![PERSON.to_owned(), ORGANISATION.to_owned()]
    );
    assert_eq!(report.organisations, 1, "{report:?}");
    assert_eq!(report.people, 3, "ada, dan, and una stripped: {report:?}");
    assert_eq!(report.purged, 1, "cara: {report:?}");
    assert_eq!(report.losses.len(), 4, "{report:?}");
    assert_eq!(phase(&migration).await, EngineMigrationPhase::Legacy);
    let state = migration.state().await.expect("state").expect("kept");
    assert!(state.cutover_at.is_none() && state.rollback_deadline.is_none());

    // --- The Contacts store holds what the engine had --------------------
    let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
    let back = tx
        .get_person(tenant, &ada.public_id, true)
        .await
        .expect("ada");
    assert_eq!(back.full_name, "Ada Byron");
    assert_eq!(back.version, renamed.version);
    assert_eq!(
        back.organisation_public_id.as_deref(),
        Some(acme.public_id.as_str())
    );
    assert_eq!(back.custom_fields.get("badge__c"), Some(&json!("A-1")));
    let newcomer = tx
        .get_person(tenant, &dan.public_id, true)
        .await
        .expect("dan, created on the engine");
    assert_eq!(newcomer.id, dan.id);
    assert_eq!(newcomer.full_name, "Dan Newcomb");
    assert_eq!(
        newcomer.custom_fields.get("nickname__c"),
        Some(&json!("Danny"))
    );
    assert!(
        !newcomer.custom_fields.contains_key("salary__c"),
        "a restricted value stays behind: {:?}",
        newcomer.custom_fields
    );
    let organisation = tx
        .get_organisation(tenant, &acme.public_id, true)
        .await
        .expect("acme");
    assert!(
        organisation.custom_fields.is_empty(),
        "the budget had nowhere to go: {:?}",
        organisation.custom_fields
    );
    // Purged on the engine, so purged here too: not in the recycle bin,
    // where anyone could restore it and its retention would start again.
    assert!(matches!(
        tx.get_person(tenant, &cara.public_id, true).await,
        Err(ContactsError::NotFound)
    ));
    let kept = tx
        .get_person(tenant, &untouched.public_id, true)
        .await
        .expect("una");
    assert_eq!(kept.version, untouched.version, "untouched since cutover");
    // Her restricted value and the one whose field the engine deleted do
    // not come back, though nobody edited her after cutover.
    assert!(
        !kept.custom_fields.contains_key("clearance__c")
            && !kept.custom_fields.contains_key("legacy__c"),
        "{:?}",
        kept.custom_fields
    );
    let definitions = tx
        .definitions(tenant, ContactCustomFieldTarget::Person)
        .await
        .expect("definitions");
    assert!(
        definitions
            .iter()
            .any(|definition| definition.api_name == "nickname__c"),
        "{definitions:?}"
    );
    // The engine deleted it, so it is not brought back to life.
    assert!(
        definitions
            .iter()
            .all(|definition| definition.api_name != "legacy__c"),
        "{definitions:?}"
    );
    let organisation_fields = tx
        .definitions(tenant, ContactCustomFieldTarget::Organisation)
        .await
        .expect("definitions");
    assert!(organisation_fields.is_empty(), "{organisation_fields:?}");
    tx.commit().await.expect("commit");

    // Contacts takes writes again, past every id the engine issued.
    let next = service
        .create_person(person("Eve Later", None), context())
        .await
        .expect("writable again");
    let sequence = |public_id: &str| {
        platform_id::PublicId::parse(public_id)
            .expect("public id")
            .sequence()
            .expect("a server id")
    };
    assert!(
        sequence(&next.public_id) > sequence(&pia.public_id),
        "{} after the purged {}",
        next.public_id,
        pia.public_id
    );
    // One audit entry names who rolled back and the losses they accepted.
    let entries = audits(tenant, ROLLED_BACK_ACTION).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    let (actor, metadata) = &entries[0];
    assert_eq!(*actor, Some(member));
    assert_eq!(metadata["accept_losses"], json!(false), "{metadata}");
    assert_eq!(metadata["losses"].as_array().map(Vec::len), Some(4));
    assert_eq!(metadata["purged"], json!(1));
    // The engine objects sleep, their records kept for a later migration.
    assert!(matches!(
        admin.describe(PERSON).await,
        Err(ObjectError::NotFound)
    ));
    assert!(migrator
        .imported_record_ids(PERSON)
        .await
        .expect("kept")
        .contains(&dan.id));

    // --- The window closes 30 days after cutover --------------------------
    if let Some(project) = &project {
        project(tenant).await;
    }
    migration.copy().await.expect("copied again");
    let again = migration
        .cutover(&BTreeMap::new())
        .await
        .expect("cut over again");
    assert!(again.joined.is_empty(), "joined once: {:?}", again.joined);
    let (task, _) = admin
        .describe("platform.activities:task")
        .await
        .expect("task");
    assert!(
        task.field("platform.activities:who")
            .is_some_and(|field| field.reference_objects.is_empty()),
        "a removed entry stays removed"
    );
    let mut tx = store.begin(tenant, Actor::System).await.expect("begin");
    let state = tx
        .engine_migration(tenant)
        .await
        .expect("state")
        .expect("started");
    tx.save_engine_migration(
        tenant,
        &EngineMigration {
            rollback_deadline: Some(Utc::now() - chrono::Duration::minutes(1)),
            ..state.clone()
        },
        Some(state.version),
    )
    .await
    .expect("past the window");
    tx.commit().await.expect("commit");
    assert!(matches!(
        migration.rollback(true).await,
        Err(MigrationError::RollbackClosed)
    ));
    assert_eq!(phase(&migration).await, EngineMigrationPhase::Engine);
}
