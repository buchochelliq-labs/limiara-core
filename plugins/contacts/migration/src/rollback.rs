//! Rolling a workspace back to the Contacts store after cutover (ADR 0035
//! §2, "Reversal").
//!
//! For [`ROLLBACK_WINDOW_DAYS`](crate::ROLLBACK_WINDOW_DAYS) after cutover
//! an administrator may hand the workspace back to the Contacts store. The
//! losses are worked out first, while the engine still serves the
//! workspace: values in engine custom fields Contacts cannot hold, such as
//! a lookup added after cutover. A rollback with any is refused with the
//! list unless the administrator accepts it.
//!
//! The rollback then freezes Contacts (`503 contacts.migrating`) and puts
//! the engine objects back to sleep, so nothing writes to either side. It
//! works the losses out again, since the engine served writes until then,
//! and stops before writing anything should there be new ones the
//! administrator did not accept: running it again with them accepted goes
//! on, and running the cutover again returns the workspace to the engine.
//!
//! The copy back writes, by internal id and without events: the custom
//! field definitions as the engine holds them; every record the engine
//! changed since cutover, organisations first; the recycle bin for records
//! the engine purged; and the public-id counters past every id the engine
//! issued. The workspace then goes back to `legacy`. Engine records, their
//! history, owners and shares stay with the sleeping objects, so a later
//! migration picks them up. Each step can be repeated, so a rollback
//! stopped part way is finished by running it again, whatever the window.
//!
//! Reads answer from the Contacts store while the rollback runs, as it
//! stood at cutover and as far as the copy has come.

use crate::admin::AbandonReport;
use crate::cutover::{checkpoint_of, CONTACTS_PLUGIN};
use crate::{Migration, MigrationError, ORGANISATION, PERSON};
use chrono::{DateTime, Utc};
use contacts_plugin::engine::{organisation_from_record, person_from_record, Definitions};
use contacts_plugin::store::Actor;
use contacts_plugin::{
    ContactCustomFieldDefinition, ContactCustomFieldTarget, EngineMigration, EngineMigrationPhase,
};
use platform_id::PublicId;
use platform_objects::import::IMPORT_BATCH_MAX;
use platform_objects::{MutationContext, ObjectCaller, ObjectService, Record};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// What a `rollback` did: before cutover it abandons the copy; after it,
/// it hands the workspace back to the Contacts store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RollbackOutcome {
    Abandoned(AbandonReport),
    Reversed(ReversalReport),
}

/// What a rollback after cutover wrote back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ReversalReport {
    /// Records the engine changed since cutover, written back.
    pub organisations: u64,
    pub people: u64,
    /// Records the engine purged, moved to the recycle bin.
    pub deleted: u64,
    /// Custom field definitions written back.
    pub definitions: u64,
    /// The losses the administrator accepted.
    pub losses: Vec<Loss>,
    /// The objects put back to sleep; empty when a resumed rollback had
    /// already done so.
    pub slept: Vec<String>,
}

/// Values a rollback cannot carry back: one field's, on one object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Loss {
    pub object: &'static str,
    /// The engine field, `custom:badge`.
    pub field: String,
    /// [`LOSS_NO_DEFINITION`] or [`LOSS_REPLACED`].
    pub reason: &'static str,
    /// Records changed since cutover that hold a value in it.
    pub records: u64,
}

/// The field has no Contacts definition to hold its values: its type has
/// no Contacts counterpart, or it is no longer in service on the engine.
pub const LOSS_NO_DEFINITION: &str = "no_definition";
/// The Contacts definition of that name is another field, which the
/// engine replaced after cutover.
pub const LOSS_REPLACED: &str = "replaced";

/// What one look over the engine found.
#[derive(Debug, Default)]
struct Plan {
    /// The definitions to write back.
    definitions: Vec<ContactCustomFieldDefinition>,
    /// Per object, the custom fields whose values go back, by v1 name.
    kept: BTreeMap<&'static str, BTreeSet<String>>,
    /// Per object, v1 names whose values go nowhere, with the reason.
    dropped: BTreeMap<&'static str, BTreeMap<String, &'static str>>,
    losses: Vec<Loss>,
    engine: Definitions,
}

impl Migration {
    /// Rolls the workspace back. Before cutover it abandons the copy
    /// ([`Migration::abandon`]). After it, within the window, it hands the
    /// workspace back to the Contacts store, accepting the losses listed
    /// in a refusal only with `accept_losses`; a rollback stopped part way
    /// goes on whatever the window.
    pub async fn rollback(&self, accept_losses: bool) -> Result<RollbackOutcome, MigrationError> {
        let Some(state) = self.state().await? else {
            return Ok(RollbackOutcome::Abandoned(self.abandon().await?));
        };
        let checkpoint = checkpoint_of(&state)?;
        let state = match state.phase {
            EngineMigrationPhase::Engine => {
                if state
                    .rollback_deadline
                    .is_some_and(|deadline| Utc::now() > deadline)
                {
                    return Err(MigrationError::RollbackClosed);
                }
                let cutover_at = state.cutover_at.ok_or(MigrationError::State)?;
                // Refused while the engine still serves the workspace, so a
                // rollback with losses nobody accepted changes nothing.
                let plan = self.plan(cutover_at).await?;
                if !plan.losses.is_empty() && !accept_losses {
                    return Err(MigrationError::RollbackLossy(plan.losses));
                }
                self.with_phase(&state, EngineMigrationPhase::Frozen, |checkpoint| {
                    checkpoint.rolling_back = true;
                })
                .await?
            }
            EngineMigrationPhase::Frozen if checkpoint.rolling_back => state,
            // A freeze before the cutover's verification passed is still a
            // copy: abandoning it lets writes resume.
            EngineMigrationPhase::Frozen if !checkpoint.cutover_verified => {
                return Ok(RollbackOutcome::Abandoned(self.abandon().await?));
            }
            EngineMigrationPhase::Frozen => {
                return Err(MigrationError::Phase(EngineMigrationPhase::Frozen))
            }
            EngineMigrationPhase::Legacy
            | EngineMigrationPhase::Copying
            | EngineMigrationPhase::Copied => {
                return Ok(RollbackOutcome::Abandoned(self.abandon().await?));
            }
        };
        let cutover_at = state.cutover_at.ok_or(MigrationError::State)?;
        let correlation = MutationContext::new(Uuid::now_v7());
        let installer = ObjectService::new(
            self.objects.clone(),
            ObjectCaller::plugin_installer(self.tenant, self.actor, CONTACTS_PLUGIN),
        );
        let slept = installer
            .sleep_plugin_objects(CONTACTS_PLUGIN, &[PERSON, ORGANISATION], correlation)
            .await?;
        // Nothing writes to either side now; the engine served writes until
        // the sleep, so the losses are worked out again before writing.
        let plan = self.plan(cutover_at).await?;
        let writing = checkpoint_of(&state)?.rollback_writing;
        if !plan.losses.is_empty() && !accept_losses && !writing {
            return Err(MigrationError::RollbackLossy(plan.losses));
        }
        let state = if writing {
            state
        } else {
            self.with_phase(&state, EngineMigrationPhase::Frozen, |checkpoint| {
                checkpoint.rollback_writing = true;
            })
            .await?
        };
        let mut report = ReversalReport {
            losses: plan.losses.clone(),
            slept,
            ..ReversalReport::default()
        };
        report.definitions = self.restore_definitions(&plan).await?;
        let (organisations, purged_organisations) = self
            .restore_records(ORGANISATION, cutover_at, &plan)
            .await?;
        let (people, purged_people) = self.restore_records(PERSON, cutover_at, &plan).await?;
        report.organisations = organisations;
        report.people = people;
        let now = Utc::now();
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        for (target, purged) in [
            (
                ContactCustomFieldTarget::Organisation,
                &purged_organisations,
            ),
            (ContactCustomFieldTarget::Person, &purged_people),
        ] {
            for batch in purged.chunks(IMPORT_BATCH_MAX) {
                report.deleted += tx.restore_deleted(self.tenant, target, batch, now).await?;
            }
        }
        let legacy = EngineMigration {
            phase: EngineMigrationPhase::Legacy,
            checkpoint: json!({}),
            checksums: json!({}),
            cutover_at: None,
            rollback_deadline: None,
            updated_at: now,
            ..state.clone()
        };
        tx.save_engine_migration(self.tenant, &legacy, Some(state.version))
            .await?;
        tx.commit().await?;
        Ok(RollbackOutcome::Reversed(report))
    }

    /// Works out what goes back and what is lost, reading the engine as
    /// the kernel's migrator. Writes nothing.
    async fn plan(&self, cutover_at: DateTime<Utc>) -> Result<Plan, MigrationError> {
        let person = self.engine.imported_object(PERSON).await?;
        let organisation = self.engine.imported_object(ORGANISATION).await?;
        let engine = Definitions::of_objects(
            self.tenant,
            &[
                (ContactCustomFieldTarget::Person, &person),
                (ContactCustomFieldTarget::Organisation, &organisation),
            ],
        );
        let mut plan = Plan::default();
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        for (object, target) in [
            (ORGANISATION, ContactCustomFieldTarget::Organisation),
            (PERSON, ContactCustomFieldTarget::Person),
        ] {
            let existing = tx.definitions(self.tenant, target).await?;
            let mut kept: BTreeSet<String> = existing
                .iter()
                .map(|definition| definition.api_name.clone())
                .collect();
            let dropped = plan.dropped.entry(object).or_default();
            for definition in engine.of(object) {
                let replaced = existing
                    .iter()
                    .any(|old| old.api_name == definition.api_name && old.id != definition.id);
                if replaced {
                    kept.remove(&definition.api_name);
                    dropped.insert(definition.api_name.clone(), LOSS_REPLACED);
                } else {
                    kept.insert(definition.api_name.clone());
                    plan.definitions.push(definition.clone());
                }
            }
            plan.kept.insert(object, kept);
        }
        tx.commit().await?;
        plan.engine = engine;
        // Values in fields nothing holds, on the records that go back.
        let mut counts: BTreeMap<(&'static str, String, &'static str), u64> = BTreeMap::new();
        for object in [ORGANISATION, PERSON] {
            let ids = self.engine.imported_record_ids(object).await?;
            for batch in ids.chunks(IMPORT_BATCH_MAX) {
                for record in self.engine.imported_records(batch).await? {
                    if !changed_since(&record, cutover_at) {
                        continue;
                    }
                    for name in plan.custom_names(&record) {
                        if let Some(reason) = plan.lost(object, &name) {
                            *counts
                                .entry((object, engine_name(&name), reason))
                                .or_default() += 1;
                        }
                    }
                }
            }
        }
        plan.losses = counts
            .into_iter()
            .map(|((object, field, reason), records)| Loss {
                object,
                field,
                reason,
                records,
            })
            .collect();
        Ok(plan)
    }

    async fn restore_definitions(&self, plan: &Plan) -> Result<u64, MigrationError> {
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        for definition in &plan.definitions {
            tx.restore_definition(self.tenant, definition).await?;
        }
        tx.commit().await?;
        Ok(plan.definitions.len() as u64)
    }

    /// Writes back the records of `object` the engine changed since
    /// cutover and raises its public-id counter past every id the engine
    /// holds. Returns how many went back, and the ids of the Contacts
    /// records the engine no longer holds.
    async fn restore_records(
        &self,
        object: &'static str,
        cutover_at: DateTime<Utc>,
        plan: &Plan,
    ) -> Result<(u64, Vec<Uuid>), MigrationError> {
        let ids = self.engine.imported_record_ids(object).await?;
        let mut restored = 0;
        let mut last_sequence = 0i64;
        for batch in ids.chunks(IMPORT_BATCH_MAX) {
            let records = self.engine.imported_records(batch).await?;
            let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
            for record in records {
                if let Some(sequence) = PublicId::parse(&record.public_id)
                    .ok()
                    .and_then(|id| id.sequence())
                    .and_then(|sequence| i64::try_from(sequence).ok())
                {
                    last_sequence = last_sequence.max(sequence);
                }
                if !changed_since(&record, cutover_at) {
                    continue;
                }
                if object == PERSON {
                    let mut person = person_from_record(&plan.engine, self.tenant, record);
                    plan.keep_custom(object, &mut person.custom_fields);
                    tx.restore_person(self.tenant, &person).await?;
                } else {
                    let mut organisation =
                        organisation_from_record(&plan.engine, self.tenant, record);
                    plan.keep_custom(object, &mut organisation.custom_fields);
                    tx.restore_organisation(self.tenant, &organisation).await?;
                }
                restored += 1;
            }
            tx.commit().await?;
        }
        let construct = if object == PERSON {
            "person"
        } else {
            "organisation"
        };
        let held: BTreeSet<Uuid> = ids.into_iter().collect();
        let mut purged = Vec::new();
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        tx.raise_public_id_counter(self.tenant, construct, last_sequence)
            .await?;
        let mut after = None;
        loop {
            let page: Vec<Uuid> = if object == PERSON {
                tx.export_people(self.tenant, after, IMPORT_BATCH_MAX as u32)
                    .await?
                    .into_iter()
                    .map(|person| person.id)
                    .collect()
            } else {
                tx.export_organisations(self.tenant, after, IMPORT_BATCH_MAX as u32)
                    .await?
                    .into_iter()
                    .map(|organisation| organisation.id)
                    .collect()
            };
            let Some(last) = page.last().copied() else {
                break;
            };
            purged.extend(page.into_iter().filter(|id| !held.contains(id)));
            after = Some(last);
        }
        tx.commit().await?;
        Ok((restored, purged))
    }
}

impl Plan {
    /// The v1 names of the record's custom values.
    fn custom_names(&self, record: &Record) -> Vec<String> {
        record
            .values
            .keys()
            .filter_map(|name| name.strip_prefix("custom:"))
            .map(|name| format!("{name}__c"))
            .collect()
    }

    /// Why the values of `name` cannot go back, if they cannot.
    fn lost(&self, object: &str, name: &str) -> Option<&'static str> {
        if let Some(reason) = self.dropped.get(object).and_then(|map| map.get(name)) {
            return Some(reason);
        }
        let kept = self
            .kept
            .get(object)
            .is_some_and(|kept| kept.contains(name));
        (!kept).then_some(LOSS_NO_DEFINITION)
    }

    /// Leaves out the values that cannot go back.
    fn keep_custom(&self, object: &str, values: &mut BTreeMap<String, serde_json::Value>) {
        values.retain(|name, _| self.lost(object, name).is_none());
    }
}

/// Whether the engine changed the record since cutover.
fn changed_since(record: &Record, cutover_at: DateTime<Utc>) -> bool {
    record.touched_at >= cutover_at || record.updated_at >= cutover_at
}

/// `badge__c` is `custom:badge`.
fn engine_name(name: &str) -> String {
    contacts_plugin::engine::engine_field(name)
}
