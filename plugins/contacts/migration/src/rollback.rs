//! Rolling a workspace back to the Contacts store after cutover (ADR 0035
//! §2, "Reversal").
//!
//! For [`ROLLBACK_WINDOW_DAYS`](crate::ROLLBACK_WINDOW_DAYS) after cutover
//! an administrator may hand the workspace back to the Contacts store. The
//! losses are worked out first, while the engine still serves the
//! workspace: values in engine custom fields Contacts cannot hold, such as
//! a lookup added after cutover, or cannot hide as the engine does, such
//! as a field with a read permission of its own. A rollback with any is
//! refused with the list unless the administrator accepts it.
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
//! changed since cutover, organisations first; the deletion for good of
//! records the engine purged, so none returns past its retention; and the
//! public-id counters past every id the engine issued. The workspace then
//! goes back to `legacy`, and one audit entry names who rolled back and
//! the losses accepted. Engine records, their history, owners and shares
//! stay with the sleeping objects, so a later migration picks them up.
//! Every write holds the migration state locked and checks it is the one
//! the rollback set, so a second run or a cutover cannot interleave. Each
//! step can be repeated, so a rollback stopped while writing is finished
//! by running it again, whatever the window; one stopped before writing
//! is not resumed after the window.
//!
//! Reads answer from the Contacts store while the rollback runs, as it
//! stood at cutover and as far as the copy has come.

use crate::admin::AbandonReport;
use crate::cutover::{checkpoint_of, CONTACTS_PLUGIN};
use crate::{Migration, MigrationError, ORGANISATION, PERSON};
use chrono::{DateTime, Utc};
use contacts_plugin::engine::{organisation_from_record, person_from_record, Definitions};
use contacts_plugin::store::{Actor, ContactsTx};
use contacts_plugin::{
    ContactCustomFieldDefinition, ContactCustomFieldTarget, ContactsError, EngineMigration,
    EngineMigrationPhase, ORGANISATIONS_CUSTOM_FIELDS_READ_PERMISSION,
    PEOPLE_CUSTOM_FIELDS_READ_PERMISSION,
};
use platform_audit::AuditEvent;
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
    /// Records the engine purged, deleted for good here too.
    pub purged: u64,
    /// Custom field definitions written back, or removed because the
    /// engine deleted their field.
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
    /// [`LOSS_NO_DEFINITION`], [`LOSS_REPLACED`] or [`LOSS_RESTRICTED`].
    pub reason: &'static str,
    /// Records changed since cutover that hold a value in it.
    pub records: u64,
}

/// The audit action a completed rollback records.
pub const ROLLED_BACK_ACTION: &str = "contacts.migration.rolled_back";
/// The field has no Contacts definition to hold its values: its type has
/// no Contacts counterpart, or it is no longer in service on the engine.
pub const LOSS_NO_DEFINITION: &str = "no_definition";
/// The Contacts definition of that name is another field, which the
/// engine replaced after cutover.
pub const LOSS_REPLACED: &str = "replaced";
/// The engine field's read permission is not the Contacts permission
/// every custom field shares, so Contacts could not hide its values from
/// those the field hides them from.
pub const LOSS_RESTRICTED: &str = "restricted";

/// What one look over the engine found.
#[derive(Debug, Default)]
struct Plan {
    /// The definitions to write back.
    definitions: Vec<ContactCustomFieldDefinition>,
    /// Per object, the custom fields whose values go back, by v1 name.
    kept: BTreeMap<&'static str, BTreeSet<String>>,
    /// Per object, v1 names whose values go nowhere, with the reason.
    dropped: BTreeMap<&'static str, BTreeMap<String, &'static str>>,
    /// Contacts definitions whose engine field was deleted after cutover,
    /// removed here too.
    retired: Vec<ContactCustomFieldDefinition>,
    /// Per object, v1 names of fields whose values the engine hides
    /// behind a read permission of their own.
    restricted: BTreeMap<&'static str, BTreeSet<String>>,
    losses: Vec<Loss>,
    engine: Definitions,
}

impl Migration {
    /// Rolls the workspace back. Before cutover it abandons the copy
    /// ([`Migration::abandon`]). After it, within the window, it hands the
    /// workspace back to the Contacts store, accepting the losses listed
    /// in a refusal only with `accept_losses`; a rollback stopped while
    /// writing goes on whatever the window.
    pub async fn rollback(&self, accept_losses: bool) -> Result<RollbackOutcome, MigrationError> {
        let Some(state) = self.state().await? else {
            return Ok(RollbackOutcome::Abandoned(self.abandon().await?));
        };
        let checkpoint = checkpoint_of(&state)?;
        match state.phase {
            EngineMigrationPhase::Engine => {}
            EngineMigrationPhase::Frozen if checkpoint.rolling_back => {}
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
        }
        let cutover_at = state.cutover_at.ok_or(MigrationError::State)?;
        // Only a rollback already writing goes on past the window; one that
        // stopped before is cancelled by running the cutover again.
        if !checkpoint.rollback_writing
            && state
                .rollback_deadline
                .is_some_and(|deadline| Utc::now() > deadline)
        {
            return Err(MigrationError::RollbackClosed);
        }
        let state = if state.phase == EngineMigrationPhase::Engine {
            // Refused while the engine still serves the workspace, so a
            // rollback with losses nobody accepted changes nothing.
            let plan = self.plan().await?;
            if !plan.losses.is_empty() && !accept_losses {
                return Err(MigrationError::RollbackLossy(plan.losses));
            }
            self.with_phase(&state, EngineMigrationPhase::Frozen, |checkpoint| {
                checkpoint.rolling_back = true;
            })
            .await?
        } else {
            state
        };
        let (state, slept) = self.sleep_objects(&state).await?;
        // Nothing writes to either side now; the engine served writes until
        // the sleep, so the losses are worked out again before writing.
        let plan = self.plan().await?;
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
        report.definitions = self.restore_definitions(&state, &plan).await?;
        let (organisations, purged_organisations) = self
            .restore_records(&state, ORGANISATION, cutover_at, &plan)
            .await?;
        let (people, purged_people) = self
            .restore_records(&state, PERSON, cutover_at, &plan)
            .await?;
        report.organisations = organisations;
        report.people = people;
        let now = Utc::now();
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        self.hold(&mut tx, &state).await?;
        // People first: purging an organisation unlinks its people, and
        // those already gone need no unlinking.
        for (target, purged) in [
            (ContactCustomFieldTarget::Person, &purged_people),
            (
                ContactCustomFieldTarget::Organisation,
                &purged_organisations,
            ),
        ] {
            for batch in purged.chunks(IMPORT_BATCH_MAX) {
                report.purged += tx.remove_purged(self.tenant, target, batch).await?;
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
        tx.append_audit(&AuditEvent::new(
            Some(self.tenant),
            Some(self.actor),
            ROLLED_BACK_ACTION,
            format!("plugin:{CONTACTS_PLUGIN}"),
            json!({
                "cutover_at": cutover_at,
                "accept_losses": accept_losses,
                "losses": report.losses,
                "organisations": report.organisations,
                "people": report.people,
                "purged": report.purged,
                "definitions": report.definitions,
                "slept": report.slept,
            }),
        ))
        .await?;
        tx.commit().await?;
        Ok(RollbackOutcome::Reversed(report))
    }

    /// Puts the objects back to sleep while the migration state is
    /// locked, so a cutover cannot return the workspace to the engine in
    /// between, and moves the state on so one that read it before fails.
    async fn sleep_objects(
        &self,
        state: &EngineMigration,
    ) -> Result<(EngineMigration, Vec<String>), MigrationError> {
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        self.hold(&mut tx, state).await?;
        let installer = ObjectService::new(
            self.objects.clone(),
            ObjectCaller::plugin_installer(self.tenant, self.actor, CONTACTS_PLUGIN),
        );
        let slept = installer
            .sleep_plugin_objects(
                CONTACTS_PLUGIN,
                &[PERSON, ORGANISATION],
                MutationContext::new(Uuid::now_v7()),
            )
            .await?;
        let moved = EngineMigration {
            updated_at: Utc::now(),
            ..state.clone()
        };
        let state = tx
            .save_engine_migration(self.tenant, &moved, Some(state.version))
            .await?;
        tx.commit().await?;
        Ok((state, slept))
    }

    /// Locks the migration state for the rest of `tx` and checks it is
    /// still `state`: a rollback another run finished, or a cutover that
    /// cancelled this one, stops it before it writes.
    async fn hold(
        &self,
        tx: &mut Box<dyn ContactsTx>,
        state: &EngineMigration,
    ) -> Result<(), MigrationError> {
        let current = tx
            .lock_engine_migration(self.tenant)
            .await?
            .ok_or(MigrationError::State)?;
        if current.version != state.version {
            return Err(ContactsError::VersionConflict.into());
        }
        Ok(())
    }

    /// Works out what goes back and what is lost, reading the engine as
    /// the kernel's migrator. Writes nothing.
    async fn plan(&self) -> Result<Plan, MigrationError> {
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
        for (object, definition, shared) in [
            (
                ORGANISATION,
                &organisation,
                ORGANISATIONS_CUSTOM_FIELDS_READ_PERMISSION,
            ),
            (PERSON, &person, PEOPLE_CUSTOM_FIELDS_READ_PERMISSION),
        ] {
            plan.restricted.insert(
                object,
                definition
                    .fields
                    .iter()
                    .filter(|field| {
                        field
                            .read_permission
                            .as_deref()
                            .is_some_and(|permission| permission != shared)
                    })
                    .filter_map(|field| field.api_name.strip_prefix("custom:"))
                    .map(|name| format!("{name}__c"))
                    .collect(),
            );
        }
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        for (object, target) in [
            (ORGANISATION, ContactCustomFieldTarget::Organisation),
            (PERSON, ContactCustomFieldTarget::Person),
        ] {
            let existing = tx.definitions(self.tenant, target).await?;
            // Only fields the engine still holds go back: one deleted there
            // after cutover is removed here too, and its values are lost.
            // The engine keeps a deleted field's name and cannot bring the
            // field back, so neither does Contacts: a definition kept, even
            // archived, would only be copied again into a name the engine
            // refuses.
            let mut kept: BTreeSet<String> = BTreeSet::new();
            let dropped = plan.dropped.entry(object).or_default();
            let held: BTreeSet<Uuid> = engine.of(object).iter().map(|field| field.id).collect();
            for definition in engine.of(object) {
                let replaced = existing
                    .iter()
                    .any(|old| old.api_name == definition.api_name && old.id != definition.id);
                if replaced {
                    dropped.insert(definition.api_name.clone(), LOSS_REPLACED);
                } else {
                    kept.insert(definition.api_name.clone());
                    plan.definitions.push(definition.clone());
                }
            }
            plan.retired
                .extend(existing.into_iter().filter(|old| !held.contains(&old.id)));
            plan.kept.insert(object, kept);
        }
        tx.commit().await?;
        plan.engine = engine;
        // Values in fields that cannot go back, on any record.
        let mut counts: BTreeMap<(&'static str, String, &'static str), u64> = BTreeMap::new();
        for object in [ORGANISATION, PERSON] {
            let ids = self.engine.imported_record_ids(object).await?;
            for batch in ids.chunks(IMPORT_BATCH_MAX) {
                // Every record, changed since cutover or not: the Contacts
                // store holds the same values for those that were not.
                for record in self.engine.imported_records(batch).await? {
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

    async fn restore_definitions(
        &self,
        state: &EngineMigration,
        plan: &Plan,
    ) -> Result<u64, MigrationError> {
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        self.hold(&mut tx, state).await?;
        for definition in &plan.definitions {
            tx.restore_definition(self.tenant, definition).await?;
        }
        for definition in &plan.retired {
            tx.remove_definition(self.tenant, definition.id).await?;
        }
        tx.commit().await?;
        Ok((plan.definitions.len() + plan.retired.len()) as u64)
    }

    /// Writes back the records of `object` the engine changed since
    /// cutover, and any holding a value that cannot go back without it,
    /// and raises its public-id counter past every id the engine
    /// issued, purged records' included. Returns how many went back, and the ids of the Contacts
    /// records the engine no longer holds.
    async fn restore_records(
        &self,
        state: &EngineMigration,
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
            self.hold(&mut tx, state).await?;
            for record in records {
                if let Some(sequence) = PublicId::parse(&record.public_id)
                    .ok()
                    .and_then(|id| id.sequence())
                    .and_then(|sequence| i64::try_from(sequence).ok())
                {
                    last_sequence = last_sequence.max(sequence);
                }
                // Unchanged records go back too when they hold a value that
                // cannot, so none stays readable in the Contacts store.
                let holds_lost = plan
                    .custom_names(&record)
                    .iter()
                    .any(|name| plan.lost(object, name).is_some());
                if !changed_since(&record, cutover_at) && !holds_lost {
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
        let issued = self.engine.imported_record_sequence(object).await?;
        let last_sequence =
            last_sequence.max(i64::try_from(issued).map_err(|_| MigrationError::State)?);
        let held: BTreeSet<Uuid> = ids.into_iter().collect();
        let mut purged = Vec::new();
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        self.hold(&mut tx, state).await?;
        tx.raise_public_id_counter(self.tenant, construct, last_sequence)
            .await?;
        let mut after = None;
        loop {
            // A row still holding a value that cannot go back, one the
            // engine record no longer carries, loses it here too.
            let page: Vec<Uuid> = if object == PERSON {
                let mut page = Vec::new();
                for mut person in tx
                    .export_people(self.tenant, after, IMPORT_BATCH_MAX as u32)
                    .await?
                {
                    page.push(person.id);
                    if held.contains(&person.id) && plan.strip(object, &mut person.custom_fields) {
                        tx.restore_person(self.tenant, &person).await?;
                    }
                }
                page
            } else {
                let mut page = Vec::new();
                for mut organisation in tx
                    .export_organisations(self.tenant, after, IMPORT_BATCH_MAX as u32)
                    .await?
                {
                    page.push(organisation.id);
                    if held.contains(&organisation.id)
                        && plan.strip(object, &mut organisation.custom_fields)
                    {
                        tx.restore_organisation(self.tenant, &organisation).await?;
                    }
                }
                page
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
        if self
            .restricted
            .get(object)
            .is_some_and(|restricted| restricted.contains(name))
        {
            return Some(LOSS_RESTRICTED);
        }
        if let Some(reason) = self.dropped.get(object).and_then(|map| map.get(name)) {
            return Some(reason);
        }
        let kept = self
            .kept
            .get(object)
            .is_some_and(|kept| kept.contains(name));
        (!kept).then_some(LOSS_NO_DEFINITION)
    }

    /// Removes the values that cannot go back; whether there were any.
    fn strip(&self, object: &str, values: &mut BTreeMap<String, serde_json::Value>) -> bool {
        let before = values.len();
        self.keep_custom(object, values);
        values.len() != before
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
