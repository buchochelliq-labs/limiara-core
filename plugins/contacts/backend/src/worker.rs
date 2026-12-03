//! Contacts background contributions, linked into the worker.
//!
//! Both contributions are declared in `plugins/contacts/plugin.toml`; the
//! worker refuses to start if these implementations and the declarations
//! diverge, and it runs them only for tenants whose Contacts installation is
//! active.

use crate::events::{
    OrganisationEventPayload, PersonEventPayload, CONTACTS_PLUGIN_ID, ORGANISATION_ARCHIVED_V1,
    ORGANISATION_CREATED_V1, ORGANISATION_DELETED_V1, ORGANISATION_UNDELETED_V1,
    ORGANISATION_UPDATED_V1, PERSON_ARCHIVED_V1, PERSON_CREATED_V1, PERSON_DELETED_V1,
    PERSON_UNDELETED_V1, PERSON_UPDATED_V1,
};
use async_trait::async_trait;
use platform_audit::AuditEvent;
use platform_events::EventEnvelope;
use platform_id::PublicId;
use platform_inbox::{ConsumerId, EventHandler, HandlerFailure};
use platform_jobs::{ClaimedJob, JobFailure, ScheduledJob};
use platform_objects::store::FieldReader;
use plugin_contract::{Manifest, ManifestError};
use plugin_runtime_native::{NativeConsumer, NativeJob, NativeWorkerPlugin};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{Postgres, Transaction};
use std::sync::Arc;
use uuid::Uuid;

pub const ACTIVITY_TIMELINE_CONSUMER_ID: &str = "platform.contacts.activity-timeline-v1";

/// Publishes the v1 events of changes the engine made for a workspace it
/// serves (ADR 0035 §4, "Events").
pub const ENGINE_EVENTS_CONSUMER_ID: &str = "platform.contacts.engine-events-v1";
pub const LIST_CURSOR_CLEANUP_JOB_ID: &str = "platform.contacts.list-cursor-cleanup-v1";

/// Upper bound on cursors removed per tenant run, so one run's transaction
/// stays short; a backlog drains over successive runs.
pub const LIST_CURSOR_CLEANUP_BATCH: i64 = 5_000;

pub const RECYCLE_BIN_PURGE_JOB_ID: &str = "platform.contacts.recycle-bin-purge-v1";

/// How long a deleted record stays in the recycle bin before the worker
/// removes it for good, as in Salesforce (ADR 0014).
pub const RECYCLE_BIN_RETENTION_DAYS: i32 = 15;

/// Upper bound on records purged per kind per tenant run.
pub const RECYCLE_BIN_PURGE_BATCH: i64 = 1_000;

const MANIFEST: &str = include_str!("../../plugin.toml");

/// The Contacts worker plugin: its manifest plus linked implementations.
pub struct ContactsWorkerPlugin {
    manifest: Manifest,
    fields: Arc<dyn FieldReader>,
}

impl ContactsWorkerPlugin {
    /// `fields` reads, and only reads, the engine fields the engine-events
    /// consumer's events name.
    pub fn new(fields: Arc<dyn FieldReader>) -> Result<Self, ManifestError> {
        Ok(Self {
            manifest: Manifest::parse_toml(MANIFEST)?,
            fields,
        })
    }
}

impl NativeWorkerPlugin for ContactsWorkerPlugin {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn consumers(&self) -> Vec<NativeConsumer> {
        let handlers: [(&str, Arc<dyn EventHandler>); 2] = [
            (
                ACTIVITY_TIMELINE_CONSUMER_ID,
                Arc::new(ActivityTimelineConsumer),
            ),
            (
                ENGINE_EVENTS_CONSUMER_ID,
                Arc::new(EngineEventsConsumer::new(self.fields.clone())),
            ),
        ];
        handlers
            .into_iter()
            .filter_map(|(id, handler)| {
                ConsumerId::parse(id)
                    .ok()
                    .map(|id| NativeConsumer { id, handler })
            })
            .collect()
    }

    fn jobs(&self) -> Vec<NativeJob> {
        vec![
            NativeJob {
                id: LIST_CURSOR_CLEANUP_JOB_ID.into(),
                job: Arc::new(ListCursorCleanupJob),
            },
            NativeJob {
                id: RECYCLE_BIN_PURGE_JOB_ID.into(),
                job: Arc::new(RecycleBinPurgeJob),
            },
        ]
    }
}

/// Projects person and organisation lifecycle events into
/// `p_contacts.activity`.
pub struct ActivityTimelineConsumer;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntityType {
    Person,
    Organisation,
}

impl EntityType {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Organisation => "organisation",
        }
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::Person => "per",
            Self::Organisation => "org",
        }
    }
}

fn classify(event_type: &str) -> Option<(EntityType, &'static str)> {
    Some(match event_type {
        PERSON_CREATED_V1 => (EntityType::Person, "created"),
        PERSON_UPDATED_V1 => (EntityType::Person, "updated"),
        PERSON_ARCHIVED_V1 => (EntityType::Person, "archived"),
        PERSON_DELETED_V1 => (EntityType::Person, "deleted"),
        PERSON_UNDELETED_V1 => (EntityType::Person, "undeleted"),
        ORGANISATION_CREATED_V1 => (EntityType::Organisation, "created"),
        ORGANISATION_UPDATED_V1 => (EntityType::Organisation, "updated"),
        ORGANISATION_ARCHIVED_V1 => (EntityType::Organisation, "archived"),
        ORGANISATION_DELETED_V1 => (EntityType::Organisation, "deleted"),
        ORGANISATION_UNDELETED_V1 => (EntityType::Organisation, "undeleted"),
        _ => return None,
    })
}

fn failure(result: Result<HandlerFailure, platform_inbox::InvalidControlCode>) -> HandlerFailure {
    // Static, pattern-valid control codes; covered by unit tests.
    result.expect("static control code is valid")
}

fn poison(control: &'static str) -> HandlerFailure {
    failure(HandlerFailure::poison(control))
}

/// Parse the public entity reference from a v1 lifecycle payload.
fn entity_reference(entity: EntityType, payload: &Value) -> Result<(String, i64), HandlerFailure> {
    let (entity_id, version) = match entity {
        EntityType::Person => serde_json::from_value::<PersonEventPayload>(payload.clone())
            .map(|payload| (payload.entity_id, payload.version)),
        EntityType::Organisation => {
            serde_json::from_value::<OrganisationEventPayload>(payload.clone())
                .map(|payload| (payload.entity_id, payload.version))
        }
    }
    .map_err(|_| poison("contacts.activity_invalid_payload"))?;
    let valid_id =
        PublicId::parse(&entity_id).is_ok_and(|parsed| parsed.prefix() == entity.prefix());
    if !valid_id || version < 1 {
        return Err(poison("contacts.activity_invalid_payload"));
    }
    Ok((entity_id, version))
}

#[async_trait]
impl EventHandler for ActivityTimelineConsumer {
    async fn handle(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        event: &EventEnvelope,
    ) -> Result<(), HandlerFailure> {
        if event.source_plugin != CONTACTS_PLUGIN_ID {
            return Err(poison("contacts.activity_foreign_source"));
        }
        let (entity, action) =
            classify(&event.event_type).ok_or_else(|| poison("contacts.activity_unknown_event"))?;
        let (entity_public_id, version) = entity_reference(entity, &event.payload)?;
        // The inbox already deduplicates per consumer; the conflict clause
        // keeps the projection idempotent if it is ever rebuilt.
        sqlx::query(
            r#"
            INSERT INTO p_contacts.activity (
              tenant_id, event_id, entity_type, entity_public_id, action,
              entity_version, actor_id, correlation_id, occurred_at
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            ON CONFLICT (tenant_id, event_id) DO NOTHING
            "#,
        )
        .bind(event.tenant_id)
        .bind(event.id)
        .bind(entity.as_str())
        .bind(&entity_public_id)
        .bind(action)
        .bind(version)
        .bind(event.actor_id)
        .bind(event.correlation_id)
        .bind(event.occurred_at)
        .execute(&mut **transaction)
        .await
        .map_err(|_| failure(HandlerFailure::retryable("contacts.activity_database")))?;
        Ok(())
    }
}

/// Publishes the v1 events of the engine's changes to People and
/// Organisations for workspaces the engine serves (ADR 0035 §3 and §4,
/// "Events"), with the engine event as causation and its actor and
/// correlation. The v1 event is appended to the outbox in the inbox's
/// transaction, so it is published exactly once per engine event.
///
/// - Record events become the v1 person and organisation events, carrying
///   the same payload as before (public id and version) and the engine
///   event's time. They are translated once the workspace is in the
///   `engine` phase: while a copy runs, or after a rollback, Contacts still
///   publishes its own events and a translation would repeat them.
/// - Field events become the four v1 custom-field definition events, with
///   the typed store's payloads, for changes made once the engine serves
///   the workspace, since before that the typed store published its own.
///
/// Only events from the engine itself are taken. Events for other objects
/// are acknowledged and dropped.
pub struct EngineEventsConsumer {
    fields: Arc<dyn FieldReader>,
}

/// The engine field event payload: the object, the field, its id (absent
/// from events published before the engine named it) and its version.
#[derive(Debug, Deserialize)]
struct FieldEventPayload {
    object: String,
    field: String,
    field_id: Option<Uuid>,
    version: i64,
}

/// What the engine's record events carry that the translation needs.
#[derive(serde::Deserialize)]
struct EngineRecordPayload {
    object: String,
    entity_id: String,
    version: i64,
}

/// The v1 event an engine record event becomes, for one of Contacts'
/// objects. v1 has no unarchive event: an unarchive moves the version, so
/// it is an update.
fn translate(event_type: &str, entity: EntityType) -> Option<&'static str> {
    use platform_objects::events::{
        RECORD_ARCHIVED_V1, RECORD_CREATED_V1, RECORD_DELETED_V1, RECORD_UNARCHIVED_V1,
        RECORD_UNDELETED_V1, RECORD_UPDATED_V1,
    };
    Some(match (event_type, entity) {
        (RECORD_CREATED_V1, EntityType::Person) => PERSON_CREATED_V1,
        (RECORD_UPDATED_V1 | RECORD_UNARCHIVED_V1, EntityType::Person) => PERSON_UPDATED_V1,
        (RECORD_ARCHIVED_V1, EntityType::Person) => PERSON_ARCHIVED_V1,
        (RECORD_DELETED_V1, EntityType::Person) => PERSON_DELETED_V1,
        (RECORD_UNDELETED_V1, EntityType::Person) => PERSON_UNDELETED_V1,
        (RECORD_CREATED_V1, EntityType::Organisation) => ORGANISATION_CREATED_V1,
        (RECORD_UPDATED_V1 | RECORD_UNARCHIVED_V1, EntityType::Organisation) => {
            ORGANISATION_UPDATED_V1
        }
        (RECORD_ARCHIVED_V1, EntityType::Organisation) => ORGANISATION_ARCHIVED_V1,
        (RECORD_DELETED_V1, EntityType::Organisation) => ORGANISATION_DELETED_V1,
        (RECORD_UNDELETED_V1, EntityType::Organisation) => ORGANISATION_UNDELETED_V1,
        _ => return None,
    })
}

/// Contacts' entity an engine object is, if it is one of Contacts' two.
fn contacts_entity(object: &str) -> Option<EntityType> {
    match object {
        crate::engine::PERSON_OBJECT => Some(EntityType::Person),
        crate::engine::ORGANISATION_OBJECT => Some(EntityType::Organisation),
        _ => None,
    }
}

#[async_trait]
impl EventHandler for EngineEventsConsumer {
    async fn handle(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        event: &EventEnvelope,
    ) -> Result<(), HandlerFailure> {
        if event.source_plugin != platform_objects::ENGINE_CONTEXT {
            return Err(poison("contacts.engine_foreign_source"));
        }
        match event.event_type.as_str() {
            platform_objects::events::FIELD_CREATED_V1
            | platform_objects::events::FIELD_UPDATED_V1 => {
                self.definition_event(transaction, event).await
            }
            _ => record_event(transaction, event).await,
        }
    }
}

impl EngineEventsConsumer {
    /// The consumer, reading the fields events name through `fields`.
    pub fn new(fields: Arc<dyn FieldReader>) -> Self {
        Self { fields }
    }

    /// Publishes the v1 definition event for an engine field event.
    async fn definition_event(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        event: &EventEnvelope,
    ) -> Result<(), HandlerFailure> {
        let payload: FieldEventPayload = serde_json::from_value(event.payload.clone())
            .map_err(|_| poison("contacts.engine_invalid_payload"))?;
        if !matches!(
            payload.object.as_str(),
            crate::engine::PERSON_OBJECT | crate::engine::ORGANISATION_OBJECT
        ) {
            return Ok(());
        }
        // Published by the typed store until the cutover, by this consumer
        // from then on; a rollback hands publishing back to the typed store.
        let migration = crate::repository::engine_migration(transaction, event.tenant_id)
            .await
            .map_err(|_| failure(HandlerFailure::retryable("contacts.engine_database")))?;
        let served = migration.is_some_and(|state| {
            state.phase == crate::EngineMigrationPhase::Engine
                && state.cutover_at.is_some_and(|at| event.occurred_at >= at)
        });
        if !served {
            return Ok(());
        }
        let field = self
            .fields
            .field(event.tenant_id, &payload.object, &payload.field)
            .await
            .map_err(|_| failure(HandlerFailure::retryable("contacts.engine_database")))?;
        let Some(field) = field else {
            // Deleted since: nothing a v1 client could still read.
            return Ok(());
        };
        let Some((event_type, definition)) = crate::engine::definition_change(
            &event.event_type,
            &payload.object,
            &field,
            payload.field_id,
            payload.version,
        ) else {
            return Ok(());
        };
        let body = serde_json::to_value(definition)
            .map_err(|_| poison("contacts.engine_invalid_payload"))?;
        let published = published_as(event, event_type, body);
        platform_outbox::append_in_transaction(transaction, &published)
            .await
            .map_err(|_| failure(HandlerFailure::retryable("contacts.engine_database")))?;
        Ok(())
    }
}

/// The v1 event published for an engine event: the engine event as its
/// causation, with its actor, correlation and time. The time is when the
/// change happened, not when it was published: a backlog, a retry or a
/// delivery held for a grant must not move it.
fn published_as(event: &EventEnvelope, event_type: &str, payload: Value) -> EventEnvelope {
    let mut published = EventEnvelope::with_context(
        event_type,
        CONTACTS_PLUGIN_ID,
        event.tenant_id,
        event.actor_id,
        event.correlation_id,
        Some(event.id),
        payload,
    );
    published.occurred_at = event.occurred_at;
    published
}

/// Publishes the v1 person or organisation event for an engine record
/// event.
async fn record_event(
    transaction: &mut Transaction<'_, Postgres>,
    event: &EventEnvelope,
) -> Result<(), HandlerFailure> {
    let payload: EngineRecordPayload = serde_json::from_value(event.payload.clone())
        .map_err(|_| poison("contacts.translator_invalid_payload"))?;
    let Some(entity) = contacts_entity(&payload.object) else {
        // Another object's record: not Contacts' to translate.
        return Ok(());
    };
    let valid_id =
        PublicId::parse(&payload.entity_id).is_ok_and(|parsed| parsed.prefix() == entity.prefix());
    if !valid_id || payload.version < 1 {
        return Err(poison("contacts.translator_invalid_payload"));
    }
    let v1_type = translate(&event.event_type, entity)
        .ok_or_else(|| poison("contacts.translator_unknown_event"))?;
    let phase: Option<String> =
        sqlx::query_scalar("SELECT phase FROM p_contacts.engine_migration WHERE tenant_id = $1")
            .bind(event.tenant_id)
            .fetch_optional(&mut **transaction)
            .await
            .map_err(|_| failure(HandlerFailure::retryable("contacts.translator_database")))?;
    if phase.as_deref() != Some("engine") {
        return Ok(());
    }
    let translated = serde_json::to_value(PersonEventPayload {
        entity_id: payload.entity_id,
        version: payload.version,
    })
    .map_err(|_| poison("contacts.translator_invalid_payload"))?;
    let envelope = published_as(event, v1_type, translated);
    platform_outbox::append_in_transaction(transaction, &envelope)
        .await
        .map_err(|_| failure(HandlerFailure::retryable("contacts.translator_outbox")))
}

/// Removes expired keyset-pagination cursors for one tenant per run.
pub struct ListCursorCleanupJob;

#[async_trait]
impl ScheduledJob for ListCursorCleanupJob {
    async fn run(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        claim: &ClaimedJob,
    ) -> Result<Value, JobFailure> {
        let deleted = sqlx::query(
            r#"
            DELETE FROM p_contacts.list_cursors
            WHERE tenant_id = $1
              AND token_hash IN (
                SELECT token_hash
                FROM p_contacts.list_cursors
                WHERE tenant_id = $1 AND expires_at < now()
                ORDER BY expires_at
                LIMIT $2
              )
            "#,
        )
        .bind(claim.tenant_id)
        .bind(LIST_CURSOR_CLEANUP_BATCH)
        .execute(&mut **transaction)
        .await
        .map_err(|_| JobFailure::new("contacts.cursor_cleanup_database").expect("valid control"))?
        .rows_affected();
        let total = claim
            .checkpoint
            .get("deleted_total")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(deleted);
        Ok(json!({ "deleted_total": total, "last_deleted": deleted }))
    }
}

/// Permanently removes people and organisations deleted more than
/// [`RECYCLE_BIN_RETENTION_DAYS`] ago, for one tenant per run (ADR 0014).
/// People linked to a purged organisation lose the link, which is a system
/// change: only their `touched_at` moves. Each run that removes anything
/// leaves one audit entry with the counts.
pub struct RecycleBinPurgeJob;

#[async_trait]
impl ScheduledJob for RecycleBinPurgeJob {
    async fn run(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        claim: &ClaimedJob,
    ) -> Result<Value, JobFailure> {
        let database = || JobFailure::new("contacts.recycle_bin_database").expect("valid control");
        let organisations: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT id FROM p_contacts.organisations
            WHERE tenant_id = $1 AND deleted_at < now() - make_interval(days => $2)
            ORDER BY deleted_at
            LIMIT $3
            "#,
        )
        .bind(claim.tenant_id)
        .bind(RECYCLE_BIN_RETENTION_DAYS)
        .bind(RECYCLE_BIN_PURGE_BATCH)
        .fetch_all(&mut **transaction)
        .await
        .map_err(|_| database())?;
        let unlinked = sqlx::query(
            "UPDATE p_contacts.people SET organisation_id = NULL, touched_at = now() \
             WHERE tenant_id = $1 AND organisation_id = ANY($2)",
        )
        .bind(claim.tenant_id)
        .bind(&organisations)
        .execute(&mut **transaction)
        .await
        .map_err(|_| database())?
        .rows_affected();
        let purged_organisations = sqlx::query(
            "DELETE FROM p_contacts.organisations WHERE tenant_id = $1 AND id = ANY($2)",
        )
        .bind(claim.tenant_id)
        .bind(&organisations)
        .execute(&mut **transaction)
        .await
        .map_err(|_| database())?
        .rows_affected();
        let purged_people = sqlx::query(
            r#"
            DELETE FROM p_contacts.people
            WHERE tenant_id = $1
              AND id IN (
                SELECT id FROM p_contacts.people
                WHERE tenant_id = $1 AND deleted_at < now() - make_interval(days => $2)
                ORDER BY deleted_at
                LIMIT $3
              )
            "#,
        )
        .bind(claim.tenant_id)
        .bind(RECYCLE_BIN_RETENTION_DAYS)
        .bind(RECYCLE_BIN_PURGE_BATCH)
        .execute(&mut **transaction)
        .await
        .map_err(|_| database())?
        .rows_affected();
        if purged_people + purged_organisations > 0 {
            let audit = AuditEvent::with_context(
                Some(claim.tenant_id),
                None,
                Uuid::now_v7(),
                None,
                "contacts.recycle-bin.purged",
                "plugin:platform.contacts",
                json!({
                    "people": purged_people,
                    "organisations": purged_organisations,
                    "people_unlinked": unlinked,
                    "retention_days": RECYCLE_BIN_RETENTION_DAYS,
                }),
            );
            platform_audit::append_in_transaction(transaction, &audit)
                .await
                .map_err(|_| database())?;
        }
        let total = claim
            .checkpoint
            .get("purged_total")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .saturating_add(purged_people + purged_organisations);
        Ok(json!({
            "purged_total": total,
            "last_people": purged_people,
            "last_organisations": purged_organisations,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform_inbox::HandlerFailureKind;
    use plugin_runtime_native::verify_worker_plugin;

    /// A field reader the contribution checks never reach.
    struct NoStore;

    #[async_trait]
    impl FieldReader for NoStore {
        async fn field(
            &self,
            _tenant_id: Uuid,
            _object: &str,
            _field: &str,
        ) -> Result<Option<platform_objects::FieldDefinition>, platform_objects::ObjectError>
        {
            Err(platform_objects::ObjectError::Invariant)
        }
    }

    #[test]
    fn published_events_keep_the_engine_event_s_context_and_time() {
        let mut engine = EventEnvelope::with_context(
            platform_objects::events::FIELD_UPDATED_V1,
            platform_objects::ENGINE_CONTEXT,
            Uuid::now_v7(),
            Some(Uuid::now_v7()),
            Uuid::now_v7(),
            None,
            json!({}),
        );
        // Released from a backlog, a retry or a hold an hour later.
        engine.occurred_at -= chrono::Duration::hours(1);
        let published = published_as(&engine, PERSON_UPDATED_V1, json!({"version": 2}));
        assert_eq!(published.occurred_at, engine.occurred_at);
        assert_eq!(published.source_plugin, CONTACTS_PLUGIN_ID);
        assert_eq!(published.causation_id, Some(engine.id));
        assert_eq!(
            (
                published.tenant_id,
                published.actor_id,
                published.correlation_id
            ),
            (engine.tenant_id, engine.actor_id, engine.correlation_id)
        );
    }

    #[test]
    fn linked_contributions_match_the_contacts_manifest() {
        let plugin =
            ContactsWorkerPlugin::new(Arc::new(NoStore)).expect("Contacts manifest parses");
        verify_worker_plugin(&plugin).expect("implementations match declarations");
        let declared = &plugin.manifest().worker.consumers[0];
        for event in &declared.events {
            assert!(classify(event).is_some(), "{event} has a timeline mapping");
        }
        let engine = &plugin.manifest().worker.consumers[1];
        assert_eq!(engine.id, ENGINE_EVENTS_CONSUMER_ID);
        assert_eq!(
            engine.events,
            [
                platform_objects::events::FIELD_CREATED_V1,
                platform_objects::events::FIELD_UPDATED_V1,
                platform_objects::events::RECORD_CREATED_V1,
                platform_objects::events::RECORD_UPDATED_V1,
                platform_objects::events::RECORD_ARCHIVED_V1,
                platform_objects::events::RECORD_UNARCHIVED_V1,
                platform_objects::events::RECORD_DELETED_V1,
                platform_objects::events::RECORD_UNDELETED_V1,
            ]
        );
        assert_eq!(plugin.manifest().worker.jobs[0].interval_seconds, 3600);
    }

    #[test]
    fn engine_record_events_become_the_v1_events() {
        use platform_objects::events::*;
        let cases = [
            (RECORD_CREATED_V1, EntityType::Person, PERSON_CREATED_V1),
            (RECORD_UPDATED_V1, EntityType::Person, PERSON_UPDATED_V1),
            (RECORD_UNARCHIVED_V1, EntityType::Person, PERSON_UPDATED_V1),
            (RECORD_ARCHIVED_V1, EntityType::Person, PERSON_ARCHIVED_V1),
            (RECORD_DELETED_V1, EntityType::Person, PERSON_DELETED_V1),
            (RECORD_UNDELETED_V1, EntityType::Person, PERSON_UNDELETED_V1),
            (
                RECORD_CREATED_V1,
                EntityType::Organisation,
                ORGANISATION_CREATED_V1,
            ),
            (
                RECORD_UPDATED_V1,
                EntityType::Organisation,
                ORGANISATION_UPDATED_V1,
            ),
            (
                RECORD_UNARCHIVED_V1,
                EntityType::Organisation,
                ORGANISATION_UPDATED_V1,
            ),
            (
                RECORD_ARCHIVED_V1,
                EntityType::Organisation,
                ORGANISATION_ARCHIVED_V1,
            ),
            (
                RECORD_DELETED_V1,
                EntityType::Organisation,
                ORGANISATION_DELETED_V1,
            ),
            (
                RECORD_UNDELETED_V1,
                EntityType::Organisation,
                ORGANISATION_UNDELETED_V1,
            ),
        ];
        for (engine, entity, v1) in cases {
            assert_eq!(translate(engine, entity), Some(v1), "{engine}");
        }
        assert_eq!(translate(RECORD_PURGED_V1, EntityType::Person), None);
        assert_eq!(
            contacts_entity(crate::engine::PERSON_OBJECT),
            Some(EntityType::Person)
        );
        assert_eq!(
            contacts_entity(crate::engine::ORGANISATION_OBJECT),
            Some(EntityType::Organisation)
        );
        assert_eq!(contacts_entity("custom:invoice"), None);
        // Every engine record event the consumer is declared for has a
        // mapping; the field events go to the definition events instead.
        let plugin =
            ContactsWorkerPlugin::new(Arc::new(NoStore)).expect("Contacts manifest parses");
        let declared = plugin
            .manifest()
            .worker
            .consumers
            .iter()
            .find(|consumer| consumer.id == ENGINE_EVENTS_CONSUMER_ID)
            .expect("the translator is declared");
        for event in declared.events.iter().filter(|event| {
            ![
                platform_objects::events::FIELD_CREATED_V1,
                platform_objects::events::FIELD_UPDATED_V1,
            ]
            .contains(&event.as_str())
        }) {
            assert!(translate(event, EntityType::Person).is_some(), "{event}");
        }
    }

    #[test]
    fn payloads_must_reference_a_valid_public_id_of_the_right_kind() {
        let person = PublicId::new("per", 7).unwrap();
        let organisation = PublicId::new("org", 7).unwrap();
        assert_eq!(
            entity_reference(
                EntityType::Person,
                &json!({"entity_id": person.as_str(), "version": 3})
            )
            .unwrap(),
            (person.as_str().to_owned(), 3)
        );
        for (entity, payload) in [
            (
                EntityType::Person,
                json!({"entity_id": organisation.as_str(), "version": 1}),
            ),
            (
                EntityType::Person,
                json!({"entity_id": "per_invalid", "version": 1}),
            ),
            (
                EntityType::Organisation,
                json!({"entity_id": organisation.as_str(), "version": 0}),
            ),
            (
                EntityType::Organisation,
                json!({"entity_id": organisation.as_str()}),
            ),
        ] {
            let error = entity_reference(entity, &payload).unwrap_err();
            assert_eq!(error.kind(), HandlerFailureKind::Poison);
            assert_eq!(error.control(), "contacts.activity_invalid_payload");
        }
    }

    #[test]
    fn controls_are_valid_static_codes() {
        for control in [
            "contacts.activity_invalid_payload",
            "contacts.activity_foreign_source",
            "contacts.activity_unknown_event",
            "contacts.engine_foreign_source",
            "contacts.engine_invalid_payload",
            "contacts.engine_database",
            "contacts.translator_invalid_payload",
            "contacts.translator_unknown_event",
            "contacts.translator_database",
            "contacts.translator_outbox",
        ] {
            assert_eq!(poison(control).control(), control);
        }
        assert!(HandlerFailure::retryable("contacts.activity_database").is_ok());
        assert!(JobFailure::new("contacts.cursor_cleanup_database").is_ok());
    }
}
