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
use platform_objects::ObjectStore;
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
    objects: Arc<dyn ObjectStore>,
}

impl ContactsWorkerPlugin {
    /// `objects` is the engine's store, through which the engine-events
    /// consumer reads the fields an event names.
    pub fn new(objects: Arc<dyn ObjectStore>) -> Result<Self, ManifestError> {
        Ok(Self {
            manifest: Manifest::parse_toml(MANIFEST)?,
            objects,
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
                Arc::new(EngineEventsConsumer::new(self.objects.clone())),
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

/// Publishes the v1 custom-field definition event for each engine change to
/// a v1 definition (ADR 0035 §4, "Events"): the same four types and
/// payloads as the typed store's, with the engine event as causation and
/// its actor and correlation. Only changes made once the engine serves the
/// workspace are published, since before that the typed store published
/// its own; anything else is acknowledged and left alone.
pub struct EngineEventsConsumer {
    objects: Arc<dyn ObjectStore>,
}

/// The engine field event payload: the object, the field and its version.
#[derive(Debug, Deserialize)]
struct FieldEventPayload {
    object: String,
    field: String,
    version: i64,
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
        let Some(field) = self.field(event.tenant_id, &payload).await? else {
            // Deleted since: nothing a v1 client could still read.
            return Ok(());
        };
        let Some((event_type, definition)) = crate::engine::definition_change(
            &event.event_type,
            &payload.object,
            &field,
            payload.version,
        ) else {
            return Ok(());
        };
        let body = serde_json::to_value(definition)
            .map_err(|_| poison("contacts.engine_invalid_payload"))?;
        let published = EventEnvelope::with_context(
            event_type,
            CONTACTS_PLUGIN_ID,
            event.tenant_id,
            event.actor_id,
            event.correlation_id,
            Some(event.id),
            body,
        );
        platform_outbox::append_in_transaction(transaction, &published)
            .await
            .map_err(|_| failure(HandlerFailure::retryable("contacts.engine_database")))?;
        Ok(())
    }
}

impl EngineEventsConsumer {
    /// The consumer, reading fields through the engine's `objects` store.
    pub fn new(objects: Arc<dyn ObjectStore>) -> Self {
        Self { objects }
    }

    /// The field an event names, as it is now, read in its own transaction.
    async fn field(
        &self,
        tenant_id: Uuid,
        payload: &FieldEventPayload,
    ) -> Result<Option<platform_objects::FieldDefinition>, HandlerFailure> {
        let retry = |_| failure(HandlerFailure::retryable("contacts.engine_database"));
        let mut tx = self.objects.begin(tenant_id).await.map_err(retry)?;
        let object = tx
            .object_by_api_name(&payload.object)
            .await
            .map_err(retry)?;
        // A read only: dropping the transaction rolls it back.
        drop(tx);
        Ok(object.and_then(|object| object.field(&payload.field).cloned()))
    }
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

    /// A store the contribution checks never reach.
    struct NoStore;

    #[async_trait]
    impl ObjectStore for NoStore {
        async fn begin(
            &self,
            _tenant_id: Uuid,
        ) -> Result<Box<dyn platform_objects::ObjectTx>, platform_objects::ObjectError> {
            Err(platform_objects::ObjectError::Invariant)
        }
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
                platform_objects::events::FIELD_UPDATED_V1
            ]
        );
        assert_eq!(plugin.manifest().worker.jobs[0].interval_seconds, 3600);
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
        ] {
            assert_eq!(poison(control).control(), control);
        }
        assert!(HandlerFailure::retryable("contacts.activity_database").is_ok());
        assert!(JobFailure::new("contacts.cursor_cleanup_database").is_ok());
    }
}
