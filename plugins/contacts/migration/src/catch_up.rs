//! Catching up with Contacts after the first copy, and verifying the two
//! sides (ADR 0035 §2, steps 3 and 5).
//!
//! Contacts stays writable until cutover, so the engine's copy falls
//! behind. A catch-up pass reads every Contacts record, compares each with
//! the engine's copy by checksum over the canonical form, and brings the
//! engine level: records new since the last pass are imported, changed ones
//! replaced, and ones Contacts has purged removed. Comparing everything,
//! rather than trusting stamps, also catches changes Contacts makes
//! without one, such as a person losing a purged organisation. History is
//! compared by entry: the engine keeps each activity entry's event id, and
//! since Contacts writes activity after the change it records, sometimes
//! out of order, the entries the engine lacks are sent with the record. Passes
//! repeat until one finds few enough changes for the final pass under the
//! freeze ([`crate::cutover`]).
//!
//! Verification reads both sides afresh and compares counts by state, an
//! order-independent digest of the per-record checksums, every record's
//! checksum and history entries, and each custom field's definition. It writes nothing but the
//! state row's checksums.

use crate::fields::FieldPlan;
use crate::{
    checksum, Aggregate, Checkpoint, Migration, MigrationError, Plans, ORGANISATION, PERSON,
};
use chrono::Utc;
use contacts_plugin::store::Actor;
use contacts_plugin::EngineMigrationPhase;
use platform_objects::import::ImportedRecord;
use platform_objects::{FieldDefinition, MutationContext, Record, ValidationRule};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// A pass that changes fewer records than this has caught up: the rest
/// can wait for the final pass under the freeze.
pub const CATCH_UP_SETTLED: u64 = 100;
/// The most passes one catch-up runs before it reports where it stands.
pub const CATCH_UP_MAX_PASSES: usize = 5;
/// The most public ids a verification lists for each kind of difference.
pub const VERIFY_LISTED: usize = 100;

/// What one pass changed on one object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectChanges {
    /// New in Contacts since the last pass.
    pub added: u64,
    /// Changed in Contacts since the last pass.
    pub replaced: u64,
    /// Purged in Contacts since the last pass.
    pub removed: u64,
}

impl ObjectChanges {
    fn total(self) -> u64 {
        self.added + self.replaced + self.removed
    }
}

/// What one catch-up pass changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassReport {
    pub organisations: ObjectChanges,
    pub people: ObjectChanges,
}

impl PassReport {
    pub fn total(&self) -> u64 {
        self.organisations.total() + self.people.total()
    }
}

/// What a catch-up did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CatchUpReport {
    pub passes: Vec<PassReport>,
    /// The last pass changed fewer than [`CATCH_UP_SETTLED`] records.
    pub settled: bool,
    /// The custom fields added since the copy.
    pub fields_added: Vec<String>,
    /// The custom fields whose definition or limits changed since the
    /// copy, brought in line.
    pub fields_updated: Vec<String>,
}

/// One object's two sides as a verification found them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ObjectVerification {
    pub contacts: StateCounts,
    pub engine: StateCounts,
    pub contacts_digest: Aggregate,
    pub engine_digest: Aggregate,
    /// In Contacts, not in the engine.
    pub missing: Vec<String>,
    /// In the engine, not in Contacts.
    pub extra: Vec<String>,
    /// On both sides, with different checksums.
    pub different: Vec<String>,
    /// On both sides, with Contacts activity entries the engine's history
    /// does not hold.
    pub history_short: Vec<String>,
    /// How many of each there were; the lists stop at [`VERIFY_LISTED`].
    pub missing_count: u64,
    pub extra_count: u64,
    pub different_count: u64,
    pub history_short_count: u64,
}

impl ObjectVerification {
    fn passed(&self) -> bool {
        self.missing_count == 0
            && self.extra_count == 0
            && self.different_count == 0
            && self.history_short_count == 0
            && self.contacts == self.engine
            && self.contacts_digest == self.engine_digest
    }
}

/// Records by state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct StateCounts {
    pub active: u64,
    pub archived: u64,
    pub deleted: u64,
}

impl StateCounts {
    fn add(&mut self, record: &ImportedRecord) {
        if record.deleted_at.is_some() {
            self.deleted += 1;
        } else if record.archived_at.is_some() {
            self.archived += 1;
        } else {
            self.active += 1;
        }
    }
}

/// A custom field whose engine definition differs from Contacts'.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FieldDifference {
    /// The Contacts definition, `badge_number__c`.
    pub definition: String,
    /// The engine field, `custom:badge_number`.
    pub field: String,
    /// What differs: `missing`, `type`, `label`, `options`, `read_only`,
    /// `description`, `required`, `unique`, `indexed`, `max_length`,
    /// `governance`, `read_permission` or `rules`.
    pub differs: Vec<&'static str>,
}

/// What a verification found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Verification {
    pub organisations: ObjectVerification,
    pub people: ObjectVerification,
    pub fields: Vec<FieldDifference>,
    pub passed: bool,
}

/// A record the engine holds, in the form Contacts' records are imported
/// in, so the two checksum alike: the organisation's name is one of its
/// values, while a person's is composed from theirs (G17).
pub fn engine_form(object: &str, record: &Record) -> ImportedRecord {
    let mut values: serde_json::Map<String, Value> = record.values.clone().into_iter().collect();
    if object == ORGANISATION {
        values.insert("name".into(), Value::String(record.name.clone()));
    }
    ImportedRecord {
        id: record.id,
        public_id: record.public_id.clone(),
        values,
        owner_id: record.owner_id,
        version: record.version,
        created_at: record.created_at,
        created_by: record.created_by,
        updated_at: record.updated_at,
        updated_by: record.updated_by,
        archived_at: record.archived_at,
        deleted_at: record.deleted_at,
        history: Vec::new(),
    }
}

fn note(list: &mut Vec<String>, count: &mut u64, public_id: &str) {
    *count += 1;
    if list.len() < VERIFY_LISTED {
        list.push(public_id.to_owned());
    }
}

impl Migration {
    /// Brings the engine level with Contacts (ADR 0035 §2, step 3), pass
    /// after pass until one changes fewer than [`CATCH_UP_SETTLED`]
    /// records, or [`CATCH_UP_MAX_PASSES`] have run. Only a copied
    /// workspace catches up. Definitions go first: fields defined since the
    /// copy are added, and those Contacts changed since are brought in line,
    /// with the rules their limits make.
    pub async fn catch_up(&self) -> Result<CatchUpReport, MigrationError> {
        let state = self.copied().await?;
        let (_, report) = self
            .catch_up_from(state, EngineMigrationPhase::Copied, CATCH_UP_SETTLED)
            .await?;
        Ok(report)
    }

    /// A catch-up from `state`, kept in `phase`: settled once a pass
    /// changes fewer than `settled_below` records. The cutover's final
    /// pass runs it under the freeze, settled only by a pass that changes
    /// nothing. Answers the state as last saved.
    pub(crate) async fn catch_up_from(
        &self,
        state: contacts_plugin::EngineMigration,
        phase: EngineMigrationPhase,
        settled_below: u64,
    ) -> Result<(contacts_plugin::EngineMigration, CatchUpReport), MigrationError> {
        let mut checkpoint: Checkpoint =
            serde_json::from_value(state.checkpoint.clone()).map_err(|_| MigrationError::State)?;
        // What was verified no longer holds once the engine moves on: kept
        // before the first write, so a catch-up that fails or stops part
        // way leaves the workspace unverified.
        checkpoint.verified = false;
        let state = self.save(&state, phase, &checkpoint).await?;
        let correlation = MutationContext::new(Uuid::now_v7());
        let plans = self.plans().await?;
        let mut report = CatchUpReport::default();
        // Definitions first: a record's values are checked against them.
        let mut tighten = Vec::new();
        for object in [ORGANISATION, PERSON] {
            let held: BTreeMap<Uuid, FieldDefinition> = self
                .engine
                .imported_object(object)
                .await?
                .fields
                .into_iter()
                .map(|field| (field.id, field))
                .collect();
            let rules: BTreeMap<String, ValidationRule> = self
                .engine
                .imported_validation_rules(object)
                .await?
                .into_iter()
                .map(|rule| (rule.name.clone(), rule))
                .collect();
            for (_, plan) in plans.of(object) {
                let Some(before) = held.get(&plan.id) else {
                    self.engine
                        .import_field(plan.object, plan.id, plan.input.clone(), correlation)
                        .await?;
                    for rule in &plan.rules {
                        self.engine
                            .import_validation_rule(plan.object, rule.clone(), correlation)
                            .await?;
                    }
                    report.fields_added.push(plan.definition.clone());
                    continue;
                };
                // Uniqueness is loosened now but tightened only after the
                // records have caught up: the engine's copies may still
                // hold duplicates Contacts has since resolved.
                let mut now = plan.input.clone();
                if now.unique && !before.unique {
                    now.unique = false;
                    tighten.push(plan);
                }
                let after = self
                    .engine
                    .reconcile_imported_field(plan.object, plan.id, now, correlation)
                    .await?;
                let mut changed = after.version != before.version;
                for rule in &plan.rules {
                    let applied = self
                        .engine
                        .reconcile_imported_validation_rule(plan.object, rule.clone(), correlation)
                        .await?;
                    changed |= rules
                        .get(&applied.name)
                        .is_none_or(|was| was.version != applied.version);
                }
                for name in rule_names(plan) {
                    if plan.rules.iter().any(|rule| rule.name == name) {
                        continue;
                    }
                    changed |= self
                        .engine
                        .remove_imported_validation_rule(plan.object, &name, correlation)
                        .await?;
                }
                if changed {
                    report.fields_updated.push(plan.definition.clone());
                }
            }
        }
        let counters = self.counters().await?;
        for _ in 0..CATCH_UP_MAX_PASSES {
            let pass = self.pass(&plans, counters, correlation).await?;
            report.passes.push(pass);
            checkpoint.catch_up_passes += 1;
            if pass.total() < settled_below {
                report.settled = true;
                break;
            }
        }
        for plan in tighten {
            self.engine
                .reconcile_imported_field(plan.object, plan.id, plan.input.clone(), correlation)
                .await?;
            if !report.fields_updated.contains(&plan.definition) {
                report.fields_updated.push(plan.definition.clone());
            }
        }
        checkpoint.caught_up_at = Some(Utc::now());
        let state = self.save(&state, phase, &checkpoint).await?;
        Ok((state, report))
    }

    /// The workspace's state, if it is copied and so may catch up or be
    /// verified.
    async fn copied(&self) -> Result<contacts_plugin::EngineMigration, MigrationError> {
        match self.state().await? {
            Some(state) if state.phase == EngineMigrationPhase::Copied => Ok(state),
            Some(state) => Err(MigrationError::Phase(state.phase)),
            None => Err(MigrationError::Phase(EngineMigrationPhase::Legacy)),
        }
    }

    /// Contacts' public id counters: organisations', then people's.
    pub(crate) async fn counters(&self) -> Result<[u64; 2], MigrationError> {
        let mut tx = self.contacts.begin(self.tenant, Actor::System).await?;
        let organisations = tx.public_id_counter(self.tenant, "organisation").await?;
        let people = tx.public_id_counter(self.tenant, "person").await?;
        tx.commit().await?;
        Ok([organisations, people].map(|counter| u64::try_from(counter).unwrap_or(0)))
    }

    /// One pass: organisations, then people, are imported or replaced
    /// batch by batch; then the records Contacts no longer holds are
    /// removed, people first, so an organisation goes only once nothing
    /// points at it.
    async fn pass(
        &self,
        plans: &Plans,
        counters: [u64; 2],
        correlation: MutationContext,
    ) -> Result<PassReport, MigrationError> {
        let mut report = PassReport::default();
        let mut seen: [BTreeSet<Uuid>; 2] = Default::default();
        for (index, object) in [ORGANISATION, PERSON].into_iter().enumerate() {
            let mut after = None;
            loop {
                let page = self.page(object, after, plans).await?;
                if page.records.is_empty() {
                    break;
                }
                after = page.last;
                let ids: Vec<Uuid> = page.records.iter().map(|record| record.id).collect();
                let held: BTreeMap<Uuid, Record> = self
                    .engine
                    .imported_records(&ids)
                    .await?
                    .into_iter()
                    .map(|record| (record.id, record))
                    .collect();
                let histories = self.engine.imported_history_ids(&ids).await?;
                let mut fresh = Vec::new();
                let mut changed = Vec::new();
                for mut record in page.records {
                    seen[index].insert(record.id);
                    match held.get(&record.id) {
                        None => fresh.push(record),
                        Some(engine) => {
                            let held_entry = |entry: &platform_objects::import::ImportedHistory| {
                                entry.id.is_some_and(|id| {
                                    histories
                                        .get(&record.id)
                                        .is_some_and(|ids| ids.contains(&id))
                                })
                            };
                            if checksum(&engine_form(object, engine)) == checksum(&record)
                                && record.history.iter().all(held_entry)
                            {
                                continue;
                            }
                            // Only the history the engine lacks, by the
                            // source's event ids: Contacts projects activity
                            // after the change, sometimes out of order.
                            let missing: Vec<_> = record
                                .history
                                .iter()
                                .filter(|entry| !held_entry(entry))
                                .cloned()
                                .collect();
                            record.history = missing;
                            changed.push(record);
                        }
                    }
                }
                if object == PERSON {
                    // An organisation created after this pass's
                    // organisations goes in before the people pointing at it.
                    let referenced: Vec<Uuid> = page.references.keys().copied().collect();
                    let present = self.engine.imported_ids(&referenced).await?;
                    let missing: Vec<&String> = page
                        .references
                        .iter()
                        .filter(|(id, _)| !present.contains(id))
                        .map(|(_, public_id)| public_id)
                        .collect();
                    if !missing.is_empty() {
                        let records = self.organisations_by_id(&missing, plans).await?;
                        report.organisations.added += records.len() as u64;
                        seen[0].extend(records.iter().map(|record| record.id));
                        self.engine
                            .import_records(ORGANISATION, records, counters[0], correlation)
                            .await?;
                    }
                }
                let changes = if object == ORGANISATION {
                    &mut report.organisations
                } else {
                    &mut report.people
                };
                changes.added += fresh.len() as u64;
                changes.replaced += changed.len() as u64;
                if !fresh.is_empty() {
                    self.engine
                        .import_records(object, fresh, counters[index], correlation)
                        .await?;
                }
                if !changed.is_empty() {
                    self.engine
                        .replace_imported_records(object, changed, counters[index], correlation)
                        .await?;
                }
            }
        }
        for (index, object) in [(1, PERSON), (0, ORGANISATION)] {
            let gone: Vec<Uuid> = self
                .engine
                .imported_record_ids(object)
                .await?
                .into_iter()
                .filter(|id| !seen[index].contains(id))
                .collect();
            for batch in gone.chunks(platform_objects::import::IMPORT_BATCH_MAX) {
                let removed = self
                    .engine
                    .remove_imported_records(object, batch, correlation)
                    .await?;
                if object == ORGANISATION {
                    report.organisations.removed += removed;
                } else {
                    report.people.removed += removed;
                }
            }
        }
        Ok(report)
    }

    /// Compares Contacts with the engine (ADR 0035 §2, step 5) and keeps
    /// both sides' digests in the state row. It changes no record; a
    /// verification that does not pass lists what differs, for a catch-up
    /// or a fix to settle.
    pub async fn verify(&self) -> Result<Verification, MigrationError> {
        let state = self.copied().await?;
        let (_, verification) = self
            .verify_from(state, EngineMigrationPhase::Copied)
            .await?;
        Ok(verification)
    }

    /// A verification from `state`, kept in `phase`; answers the state as
    /// saved.
    pub(crate) async fn verify_from(
        &self,
        state: contacts_plugin::EngineMigration,
        phase: EngineMigrationPhase,
    ) -> Result<(contacts_plugin::EngineMigration, Verification), MigrationError> {
        let plans = self.plans().await?;
        let mut verification = Verification::default();
        for object in [ORGANISATION, PERSON] {
            let target = if object == ORGANISATION {
                &mut verification.organisations
            } else {
                &mut verification.people
            };
            let mut seen = BTreeSet::new();
            let mut after = None;
            loop {
                let page = self.page(object, after, &plans).await?;
                if page.records.is_empty() {
                    break;
                }
                after = page.last;
                let ids: Vec<Uuid> = page.records.iter().map(|record| record.id).collect();
                let held: BTreeMap<Uuid, Record> = self
                    .engine
                    .imported_records(&ids)
                    .await?
                    .into_iter()
                    .map(|record| (record.id, record))
                    .collect();
                let histories = self.engine.imported_history_ids(&ids).await?;
                for record in &page.records {
                    seen.insert(record.id);
                    let sum = checksum(record);
                    target.contacts.add(record);
                    target.contacts_digest.add(&sum)?;
                    match held.get(&record.id) {
                        None => note(
                            &mut target.missing,
                            &mut target.missing_count,
                            &record.public_id,
                        ),
                        Some(engine) => {
                            let held = engine_form(object, engine);
                            let engine_sum = checksum(&held);
                            target.engine.add(&held);
                            target.engine_digest.add(&engine_sum)?;
                            if engine_sum != sum {
                                note(
                                    &mut target.different,
                                    &mut target.different_count,
                                    &record.public_id,
                                );
                            }
                            let had = histories.get(&record.id);
                            let lacking = record.history.iter().any(|entry| {
                                entry
                                    .id
                                    .is_none_or(|id| !had.is_some_and(|ids| ids.contains(&id)))
                            });
                            if lacking {
                                note(
                                    &mut target.history_short,
                                    &mut target.history_short_count,
                                    &record.public_id,
                                );
                            }
                        }
                    }
                }
            }
            let extra: Vec<Uuid> = self
                .engine
                .imported_record_ids(object)
                .await?
                .into_iter()
                .filter(|id| !seen.contains(id))
                .collect();
            for batch in extra.chunks(platform_objects::import::IMPORT_BATCH_MAX) {
                for record in self.engine.imported_records(batch).await? {
                    let held = engine_form(object, &record);
                    target.engine.add(&held);
                    target.engine_digest.add(&checksum(&held))?;
                    note(
                        &mut target.extra,
                        &mut target.extra_count,
                        &record.public_id,
                    );
                }
            }
            let fields = self.engine.imported_object(object).await?.fields;
            let rules = self.engine.imported_validation_rules(object).await?;
            for (_, plan) in plans.of(object) {
                let differs = match fields.iter().find(|field| field.id == plan.id) {
                    None => vec!["missing"],
                    Some(field) => {
                        let mut differs = field_differences(field, &plan.input);
                        if rule_differences(plan, &rules) {
                            differs.push("rules");
                        }
                        differs
                    }
                };
                if !differs.is_empty() {
                    verification.fields.push(FieldDifference {
                        definition: plan.definition.clone(),
                        field: plan.field.clone(),
                        differs,
                    });
                }
            }
        }
        verification.passed = verification.organisations.passed()
            && verification.people.passed()
            && verification.fields.is_empty();
        let mut checkpoint: Checkpoint =
            serde_json::from_value(state.checkpoint.clone()).map_err(|_| MigrationError::State)?;
        checkpoint.checksums.organisations = verification.organisations.contacts_digest.clone();
        checkpoint.checksums.people = verification.people.contacts_digest.clone();
        checkpoint.verified_at = Some(Utc::now());
        checkpoint.verified = verification.passed;
        let state = self.save(&state, phase, &checkpoint).await?;
        Ok((state, verification))
    }
}

/// What differs between an engine field and the definition it came from.
fn field_differences(
    field: &FieldDefinition,
    input: &platform_objects::CreateField,
) -> Vec<&'static str> {
    let mut differs = Vec::new();
    if field.field_type != input.field_type {
        differs.push("type");
    }
    if field.label != input.label {
        differs.push("label");
    }
    let options = |options: &[platform_objects::PicklistOption]| -> Vec<(String, String)> {
        options
            .iter()
            .map(|option| (option.value.clone(), option.label.clone()))
            .collect()
    };
    if options(&field.options) != options(&input.options) {
        differs.push("options");
    }
    if field.read_only != input.read_only {
        differs.push("read_only");
    }
    if field.description != input.description {
        differs.push("description");
    }
    if field.required != input.required {
        differs.push("required");
    }
    if field.unique != input.unique {
        differs.push("unique");
    }
    if field.indexed != (input.indexed || input.unique) {
        differs.push("indexed");
    }
    if field.max_length
        != platform_objects::values::stored_max_length(field.field_type, input.max_length)
    {
        differs.push("max_length");
    }
    if field.governance != input.governance {
        differs.push("governance");
    }
    if field.read_permission != input.read_permission {
        differs.push("read_permission");
    }
    differs
}

/// The rules a definition's limits may become, whether or not it has them
/// now: `<name>_<limit>` for each limit [`fields::plan`] turns into a rule.
fn rule_names(plan: &FieldPlan) -> Vec<String> {
    let name = plan.field.strip_prefix("custom:").unwrap_or(&plan.field);
    ["min_length", "max_length", "minimum", "maximum"]
        .iter()
        .map(|limit| format!("{name}_{limit}"))
        .collect()
}

/// Whether the engine's rules for a definition's limits differ from the
/// ones its limits make now.
fn rule_differences(plan: &FieldPlan, rules: &[ValidationRule]) -> bool {
    let key = |name: &str, condition: &str, message: &str| {
        (
            name.to_owned(),
            condition.to_owned(),
            message.trim().to_owned(),
        )
    };
    let wanted: BTreeSet<_> = plan
        .rules
        .iter()
        .map(|rule| key(&rule.name, &rule.condition, &rule.message))
        .collect();
    let names = rule_names(plan);
    let held: BTreeSet<_> = rules
        .iter()
        .filter(|rule| names.contains(&rule.name))
        .map(|rule| key(&rule.name, &rule.condition, &rule.message))
        .collect();
    wanted != held
}
