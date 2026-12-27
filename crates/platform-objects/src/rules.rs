//! Validation rules (ADR 0021, #298): metadata that blocks saves.
//!
//! Rules are formulas checked against metadata when saved and evaluated in
//! the save transaction, in system context, before anything is written.

use crate::events::Change;
use crate::formula::check::{Catalog, Purpose};
use crate::formula::{self, Env, FieldRef, Formula, Type, Value};
use crate::service::{MutationContext, ObjectService};
use crate::{
    CreateValidationRule, FieldType, ObjectDefinition, ObjectError, ObjectTx, Record,
    UpdateValidationRule, ValidationIssue, ValidationRule,
};
use chrono::{DateTime, Utc};
use std::collections::btree_map::Entry;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Rules per object.
pub const RULES_PER_OBJECT_MAX: usize = 100;
const MESSAGE_MAX: usize = 255;
const DESCRIPTION_MAX: usize = 1000;

/// The objects a formula on `base` may reach through lookups, by id.
pub(crate) async fn formula_objects(
    tx: &mut dyn ObjectTx,
    base: &ObjectDefinition,
) -> Result<BTreeMap<Uuid, ObjectDefinition>, ObjectError> {
    let mut objects = BTreeMap::from([(base.id, base.clone())]);
    let mut frontier = vec![base.id];
    for _ in 0..formula::limits::HOPS {
        let mut next = Vec::new();
        for id in frontier {
            let targets: Vec<Uuid> = objects[&id]
                .fields
                .iter()
                .filter(|field| field.is_active() && field.field_type.is_reference())
                .filter_map(|field| field.reference_object_id)
                .collect();
            for target in targets {
                if objects.contains_key(&target) {
                    continue;
                }
                // A suspended plugin object (ADR 0033 §2) stays in the
                // catalog: rules and formulas that read through a lookup
                // into it keep compiling, so disabling a plugin never
                // blocks saves on the objects that point at it.
                if let Some(object) = tx
                    .object_by_id(target)
                    .await?
                    .filter(|object| object.status == crate::DefinitionStatus::Active)
                {
                    objects.insert(target, object);
                    next.push(target);
                }
            }
        }
        frontier = next;
    }
    Ok(objects)
}

/// The objects a rule on `base` may reach: those its lookups lead to
/// ([`formula_objects`]), and those whose lookups point at it, whose
/// records `RELATEDCOUNT` counts.
pub(crate) async fn rule_objects(
    tx: &mut dyn ObjectTx,
    base: &ObjectDefinition,
) -> Result<BTreeMap<Uuid, ObjectDefinition>, ObjectError> {
    let mut objects = formula_objects(tx, base).await?;
    // Objects whose lookups in service point here, and the base's own
    // plugin's objects, suspended ones included: as for lookups, a rule
    // counting a disabled plugin's records keeps compiling, and so does one
    // checked while the plugin is installed, before it is in service.
    let mut candidates: Vec<Uuid> = tx
        .fields_referencing_object(base.id)
        .await?
        .into_iter()
        .map(|field| field.object_id)
        .collect();
    if let Some(plugin) = &base.owner_plugin {
        candidates.extend(
            tx.objects_owned_by(plugin)
                .await?
                .into_iter()
                .map(|object| object.id),
        );
    }
    for id in candidates {
        if objects.contains_key(&id) {
            continue;
        }
        let Some(object) = tx
            .object_by_id(id)
            .await?
            .filter(|object| object.status == crate::DefinitionStatus::Active)
        else {
            continue;
        };
        let points_here = object.fields.iter().any(|field| {
            field.status == crate::DefinitionStatus::Active
                && field.field_type.is_reference()
                && field.field_type != FieldType::RelatedTo
                && field.reference_object_id == Some(base.id)
        });
        if points_here {
            objects.insert(id, object);
        }
    }
    Ok(objects)
}

fn compile_rule(
    condition: &str,
    base: &ObjectDefinition,
    objects: &BTreeMap<Uuid, ObjectDefinition>,
) -> Result<Formula, formula::parse::FormulaError> {
    let catalog = Catalog::new(base, objects, Purpose::Save).counting_related();
    formula::compile(condition, &catalog, Some(Type::Boolean))
}

/// Whether a rule's condition compiles against an object as defined here,
/// such as in a replica that leaves out lookups to objects the member
/// cannot read.
pub(crate) fn compiles(
    condition: &str,
    base: &ObjectDefinition,
    objects: &BTreeMap<Uuid, ObjectDefinition>,
) -> bool {
    compile_rule(condition, base, objects).is_ok()
}

fn issue(field: &str, code: &'static str, detail: impl Into<String>) -> ValidationIssue {
    ValidationIssue::new(field, code, detail)
}

pub(crate) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_lowercase())
        && name.len() <= 63
        && chars.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_'
        })
}

/// Checks a rule's text and target field, compiling its condition.
fn check_rule(
    rule: &ValidationRule,
    base: &ObjectDefinition,
    objects: &BTreeMap<Uuid, ObjectDefinition>,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    if !valid_name(&rule.name) {
        issues.push(issue(
            "name",
            "rules.name_invalid",
            "use a lowercase letter, then lowercase letters, digits or underscores, up to 63",
        ));
    }
    if rule
        .description
        .as_ref()
        .is_some_and(|text| text.chars().count() > DESCRIPTION_MAX)
    {
        issues.push(issue(
            "description",
            "rules.description_invalid",
            format!("use at most {DESCRIPTION_MAX} characters"),
        ));
    }
    let length = rule.message.chars().count();
    if length == 0 || length > MESSAGE_MAX || rule.message.chars().any(char::is_control) {
        issues.push(issue(
            "message",
            "rules.message_invalid",
            format!("write a message of 1 to {MESSAGE_MAX} characters on one line"),
        ));
    }
    if let Some(field) = &rule.error_field {
        if field != "name" && base.field(field).is_none() {
            issues.push(issue(
                "error_field",
                "rules.field_unknown",
                format!("{} has no field {field}", base.api_name),
            ));
        }
    }
    if let Err(error) = compile_rule(&rule.condition, base, objects) {
        issues.push(issue(
            "condition",
            "rules.condition_invalid",
            format!("{} (at position {})", error.message, error.position),
        ));
    }
    issues
}

/// A plugin's rule may count, with `RELATEDCOUNT`, only the records of the
/// plugin's own objects or of a dependency's.
fn counting_outside(
    rule: &ValidationRule,
    base: &ObjectDefinition,
    objects: &BTreeMap<Uuid, ObjectDefinition>,
    plugin_id: &str,
    dependencies: &[&str],
) -> Vec<ValidationIssue> {
    let Ok(formula) = compile_rule(&rule.condition, base, objects) else {
        return Vec::new();
    };
    formula
        .related()
        .into_iter()
        .filter(|related| {
            let owner = objects
                .get(&related.object)
                .and_then(|object| object.owner_plugin.as_deref());
            !owner.is_some_and(|owner| owner == plugin_id || dependencies.contains(&owner))
        })
        .map(|related| {
            issue(
                "condition",
                RULE_COUNTING_OUTSIDE_PLUGIN,
                format!(
                    "a plugin's rule counts only its own objects' records or a dependency's, not {}'s",
                    related.object_api_name
                ),
            )
        })
        .collect()
}

/// The validation rules, formula fields and automations in the workspace
/// whose formulas still compile, each with the object it belongs to, for
/// refusing changes that would break them.
pub(crate) async fn compiling_dependents(
    tx: &mut dyn ObjectTx,
) -> Result<BTreeMap<Uuid, Uuid>, ObjectError> {
    let mut working = BTreeMap::new();
    let mut catalogs: BTreeMap<Uuid, Option<BTreeMap<Uuid, ObjectDefinition>>> = BTreeMap::new();
    let mut object_ids: Vec<Uuid> = tx
        .list_objects()
        .await?
        .into_iter()
        .map(|object| object.id)
        .collect();
    let rules = tx.all_validation_rules().await?;
    object_ids.extend(rules.iter().map(|rule| rule.object_id));
    let automations = tx.all_automations().await?;
    object_ids.extend(automations.iter().map(|automation| automation.object_id));
    for object_id in object_ids {
        if let Entry::Vacant(entry) = catalogs.entry(object_id) {
            let catalog = match tx
                .object_by_id(object_id)
                .await?
                .filter(ObjectDefinition::is_active)
            {
                Some(object) => Some(rule_objects(tx, &object).await?),
                None => None,
            };
            entry.insert(catalog);
        }
    }
    // Only active rules run, so only they keep fields. A rule needs the
    // fields its condition reads and the field it shows its message on.
    for rule in rules.iter().filter(|rule| rule.active) {
        if let Some(Some(objects)) = catalogs.get(&rule.object_id) {
            let object = &objects[&rule.object_id];
            let target_exists = rule
                .error_field
                .as_deref()
                .is_none_or(|field| field == "name" || object.field(field).is_some());
            if target_exists && compile_rule(&rule.condition, object, objects).is_ok() {
                working.insert(rule.id, rule.object_id);
            }
        }
    }
    for (object_id, objects) in &catalogs {
        let Some(objects) = objects else { continue };
        let object = &objects[object_id];
        for field in object
            .fields
            .iter()
            .filter(|field| field.is_active() && field.field_type == FieldType::Formula)
        {
            let (Some(formula), Some(kind)) = (&field.formula, field.formula_type) else {
                continue;
            };
            if crate::formula_fields::compile_field(formula, kind, object, objects, Some(field.id))
                .is_ok()
            {
                working.insert(field.id, *object_id);
            }
        }
    }
    crate::automation::working_automations(tx, &automations, &catalogs, &mut working).await?;
    Ok(working)
}

/// What a rule reads: the record being saved, its previous version and
/// the records its lookups reach, loaded in system context.
pub(crate) struct RuleEnv<'a> {
    pub(crate) record: &'a Record,
    pub(crate) prior: Option<&'a Record>,
    pub(crate) related: &'a BTreeMap<Vec<String>, Option<Record>>,
    pub(crate) clock: crate::Clock,
    /// What each `RELATEDCOUNT` counted for the record.
    pub(crate) counts: &'a [(formula::Related, f64)],
    /// The `RELATEDCOUNT` evaluation reached and found uncounted, so the
    /// rule counts it and evaluates again: records are counted only when
    /// the rule's condition needs them.
    pub(crate) asked: Option<&'a std::sync::Mutex<Option<formula::Related>>>,
}

impl Env for RuleEnv<'_> {
    fn value(&self, field: &FieldRef) -> Value {
        let source = if field.hops.is_empty() {
            Some(self.record)
        } else {
            self.related.get(&field.hops).and_then(Option::as_ref)
        };
        source.map_or(Value::Null, |record| {
            formula::record_value(record, &field.leaf)
        })
    }

    fn prior(&self, field: &FieldRef) -> Value {
        self.prior.map_or(Value::Null, |record| {
            formula::record_value(record, &field.leaf)
        })
    }

    fn is_new(&self) -> bool {
        self.prior.is_none()
    }

    fn now(&self) -> DateTime<Utc> {
        self.clock.now
    }

    fn today(&self) -> chrono::NaiveDate {
        self.clock.today()
    }

    fn related_count(&self, related: &formula::Related) -> Option<f64> {
        let count = self
            .counts
            .iter()
            .find(|(counted, _)| counted == related)
            .map(|(_, count)| *count);
        if count.is_none() {
            if let Some(Ok(mut asked)) = self.asked.map(std::sync::Mutex::lock) {
                *asked = Some(related.clone());
            }
        }
        count
    }
}

/// The most records one `RELATEDCOUNT` counts for one save: those that
/// meet its condition. A rule that would count more cannot be checked, and
/// the save is refused ([`RULE_COUNTS_TOO_MANY`]) rather than read without
/// bound.
pub const RELATED_COUNT_MAX: i64 = 2_000;
/// The most records one `RELATEDCOUNT` reads for one save, those that do
/// not meet its condition included.
pub const RELATED_SCAN_MAX: i64 = 20_000;
/// The records one read takes while counting.
const RELATED_PAGE: i64 = 500;
/// A rule's author may not count the records its `RELATEDCOUNT` names.
pub const RULE_COUNTING_NOT_ALLOWED: &str = "rules.counting_not_allowed";
/// A plugin's rule counts records of an object outside the plugin and its
/// dependencies.
pub const RULE_COUNTING_OUTSIDE_PLUGIN: &str = "rules.counting_outside_plugin";
/// A rule's `RELATEDCOUNT` reaches more records than one save reads.
pub const RULE_COUNTS_TOO_MANY: &str = "records.validation_rule_too_many";

/// What counting a rule's related records found.
pub(crate) enum Counted {
    Count(f64),
    /// More records than [`RELATED_COUNT_MAX`] meet the condition, or more
    /// than [`RELATED_SCAN_MAX`] point at the record.
    TooMany,
    /// The count cannot be made: its field or condition is broken.
    Broken,
}

/// Counts, in system context, the records `related` names for `record`:
/// those of its object whose field points at the record, outside the
/// recycle bin, that meet its condition. A rule counts every such record,
/// as it checks every field, whoever saves. The records are read a page at
/// a time, at most [`RELATED_SCAN_MAX`] of them, and at most
/// [`RELATED_COUNT_MAX`] may meet the condition: past either, the rule
/// cannot be checked.
pub(crate) async fn count_related(
    tx: &mut dyn ObjectTx,
    objects: &BTreeMap<Uuid, ObjectDefinition>,
    record: &Record,
    related: &formula::Related,
    clock: crate::Clock,
) -> Result<Counted, ObjectError> {
    let Some(field_id) = objects
        .get(&related.object)
        .and_then(|object| object.field(&related.field))
        .map(|field| field.id)
    else {
        return Ok(Counted::Broken);
    };
    let mut count = 0_i64;
    let mut scanned = 0_i64;
    let mut after = None;
    let none = BTreeMap::new();
    loop {
        let page = tx
            .referencing_through(record.id, field_id, after, RELATED_PAGE)
            .await?;
        let Some(last) = page.last() else {
            break;
        };
        after = Some(last.id);
        let full = i64::try_from(page.len()).unwrap_or(i64::MAX) >= RELATED_PAGE;
        for detail in &page {
            scanned += 1;
            if scanned > RELATED_SCAN_MAX {
                return Ok(Counted::TooMany);
            }
            if detail.deleted_at.is_some() || detail.object_id != related.object {
                continue;
            }
            let counts = match &related.condition {
                None => true,
                Some(condition) => {
                    let env = RuleEnv {
                        record: detail,
                        prior: None,
                        related: &none,
                        clock,
                        counts: &[],
                        asked: None,
                    };
                    match formula::evaluate(condition, &env) {
                        Ok(value) => value == Value::Bool(true),
                        Err(_) => return Ok(Counted::Broken),
                    }
                }
            };
            if counts {
                count += 1;
                if count > RELATED_COUNT_MAX {
                    return Ok(Counted::TooMany);
                }
            }
        }
        if !full {
            break;
        }
    }
    Ok(Counted::Count(f64::from(
        u32::try_from(count).map_err(|_| ObjectError::Invariant)?,
    )))
}

/// Loads, in system context, the active records a formula's lookup chains
/// reach from `record`.
pub(crate) async fn related_records(
    tx: &mut dyn ObjectTx,
    base: &ObjectDefinition,
    objects: &BTreeMap<Uuid, ObjectDefinition>,
    record: &Record,
    chains: &[Vec<String>],
    loaded: &mut BTreeMap<Vec<String>, Option<Record>>,
) -> Result<(), ObjectError> {
    for chain in chains {
        if loaded.contains_key(chain) {
            continue;
        }
        let (hop, through) = chain.split_last().ok_or(ObjectError::Invariant)?;
        let parent = if through.is_empty() {
            Some(record.clone())
        } else {
            loaded.get(through).cloned().flatten()
        };
        let mut object = base;
        for segment in through {
            let target = object
                .field(segment)
                .and_then(|field| field.reference_object_id)
                .and_then(|id| objects.get(&id));
            match target {
                Some(target) => object = target,
                None => break,
            }
        }
        let target_object = object
            .field(hop)
            .and_then(|field| field.reference_object_id);
        let target = match (parent, target_object) {
            (Some(parent), Some(target_object)) => {
                match parent.values.get(hop).and_then(serde_json::Value::as_str) {
                    Some(public_id) => tx.record_by_public_id(public_id).await?.filter(|found| {
                        found.object_id == target_object && found.deleted_at.is_none()
                    }),
                    None => None,
                }
            }
            _ => None,
        };
        loaded.insert(chain.clone(), target);
    }
    Ok(())
}

impl ObjectService {
    /// Blocks the save when an active rule's condition is true (ADR 0021).
    /// `prior` is the stored record for updates, `None` for creates.
    pub(crate) async fn enforce_rules(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        prior: Option<&Record>,
        record: &Record,
    ) -> Result<(), ObjectError> {
        let rules: Vec<ValidationRule> = tx
            .validation_rules(object.id)
            .await?
            .into_iter()
            .filter(|rule| rule.active)
            .collect();
        if rules.is_empty() {
            return Ok(());
        }
        let objects = rule_objects(tx, object).await?;
        let mut related = BTreeMap::new();
        let clock = self.clock(&mut *tx).await?;
        let mut issues = Vec::new();
        for rule in &rules {
            let field = rule.error_field.as_deref().unwrap_or("record");
            let broken = || {
                issue(
                    field,
                    "records.validation_rule_error",
                    format!(
                        "the validation rule {} cannot be checked; ask an administrator to correct it",
                        rule.name
                    ),
                )
            };
            let Ok(formula) = compile_rule(&rule.condition, object, &objects) else {
                issues.push(broken());
                continue;
            };
            related_records(
                tx,
                object,
                &objects,
                record,
                &formula.hop_chains(),
                &mut related,
            )
            .await?;
            // Evaluated first with nothing counted: a condition that does not
            // reach its RELATEDCOUNT, such as one that only applies when a
            // field changes, reads no related records. Each count the
            // evaluation reaches is made, then the rule is evaluated again.
            let mut counts = Vec::new();
            let asked = std::sync::Mutex::new(None);
            let outcome = loop {
                if let Ok(mut asked) = asked.lock() {
                    *asked = None;
                }
                let env = RuleEnv {
                    record,
                    prior,
                    related: &related,
                    clock,
                    counts: &counts,
                    asked: Some(&asked),
                };
                let result = formula::evaluate(&formula, &env);
                let wanted = asked.lock().ok().and_then(|mut asked| asked.take());
                match (result, wanted) {
                    (Err(_), Some(wanted))
                        if !counts.iter().any(|(counted, _)| counted == &wanted) =>
                    {
                        match count_related(tx, &objects, record, &wanted, clock).await? {
                            Counted::Count(count) => counts.push((wanted, count)),
                            Counted::TooMany => break Err(true),
                            Counted::Broken => break Err(false),
                        }
                    }
                    (Ok(value), _) => break Ok(value),
                    (Err(_), _) => break Err(false),
                }
            };
            match outcome {
                Ok(Value::Bool(true)) => issues.push(issue(
                    field,
                    "records.validation_rule",
                    rule.message.clone(),
                )),
                Ok(_) => {}
                // Worded for the member, who may not know the rule: its
                // name stays in the definitions.
                Err(true) => issues.push(issue(
                    field,
                    RULE_COUNTS_TOO_MANY,
                    "this cannot be saved yet: a rule would need to check too many related records"
                        .to_owned(),
                )),
                Err(false) => issues.push(broken()),
            }
        }
        if issues.is_empty() {
            Ok(())
        } else {
            Err(ObjectError::Validation(issues))
        }
    }

    /// A workspace rule may count, with `RELATEDCOUNT`, only the records of
    /// objects whose every record its author may read: a rule counts all of
    /// them, whoever saves, and its outcome would reveal how many there are.
    /// Administrators who manage objects may count any; anyone else needs
    /// read and view all on the counted object.
    async fn check_counting(
        &self,
        tx: &mut dyn ObjectTx,
        rule: &ValidationRule,
        base: &ObjectDefinition,
        objects: &BTreeMap<Uuid, ObjectDefinition>,
    ) -> Result<Vec<ValidationIssue>, ObjectError> {
        if self.caller().can_manage() {
            return Ok(Vec::new());
        }
        let Ok(formula) = compile_rule(&rule.condition, base, objects) else {
            return Ok(Vec::new());
        };
        let access = self.access(tx).await?;
        Ok(formula
            .related()
            .into_iter()
            .filter(|related| {
                let flags = access.for_object(related.object);
                !(flags.read && flags.view_all)
            })
            .map(|related| {
                issue(
                    "condition",
                    RULE_COUNTING_NOT_ALLOWED,
                    format!(
                        "RELATEDCOUNT counts every record of {}; only someone who may view all of them may count them",
                        related.object_api_name
                    ),
                )
            })
            .collect())
    }

    /// An object's validation rules. Administrators (`objects.manage`) see
    /// every rule; anyone else who can read the object sees its active rules,
    /// which constrain their saves and which a synced device checks offline
    /// (ADR 0021, "Reading rules"). To anyone else the object is unknown.
    pub async fn validation_rules(
        &self,
        api_name: &str,
    ) -> Result<Vec<ValidationRule>, ObjectError> {
        let manage = self.caller().can_manage();
        let mut tx = self.begin().await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        if !manage {
            let access = self.access(tx.as_mut()).await?;
            if !access.for_object(object.id).read {
                return Err(ObjectError::NotFound);
            }
        }
        let mut rules = tx.validation_rules(object.id).await?;
        tx.commit().await?;
        if !manage {
            rules.retain(|rule| rule.active);
        }
        Ok(rules)
    }

    pub async fn create_validation_rule(
        &self,
        api_name: &str,
        input: CreateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let rule = self
            .insert_rule_in(tx.as_mut(), &object, input, context)
            .await?;
        tx.commit().await?;
        Ok(rule)
    }

    /// Adds a validation rule to an object as
    /// [`ObjectService::create_validation_rule`] would, but on any active
    /// object, suspended and dormant ones included, for a migration (ADR
    /// 0035 §2: Contacts' value limits that a field cannot hold). A rule of
    /// the same name already there is answered unchanged, so a restarted
    /// migration repeats it safely. Only the kernel's migrator may call it.
    pub async fn import_validation_rule(
        &self,
        api_name: &str,
        input: CreateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin_source().await?;
        let rule = self
            .import_rule_in(tx.as_mut(), api_name, input, context)
            .await?;
        tx.commit().await?;
        Ok(rule)
    }

    pub(crate) async fn import_rule_in(
        &self,
        tx: &mut dyn ObjectTx,
        api_name: &str,
        input: CreateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        tx.lock_metadata().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .filter(|object| object.status == crate::DefinitionStatus::Active)
            .ok_or(ObjectError::NotFound)?;
        let name = input.name.trim();
        if let Some(existing) = tx
            .validation_rules(object.id)
            .await?
            .into_iter()
            .find(|rule| rule.name == name)
        {
            return Ok(existing);
        }
        self.insert_rule_in(tx, &object, input, context).await
    }

    /// Makes a rule an earlier import added match `input` (ADR 0035 §2: a
    /// Contacts field's limit that changed), adding it when missing, on any
    /// active object, dormant ones included. Answers the rule unchanged when
    /// nothing differs. Only the kernel's migrator may call it.
    pub async fn reconcile_imported_validation_rule(
        &self,
        api_name: &str,
        input: CreateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = imported_object(tx.as_mut(), api_name).await?;
        let rule = self
            .set_rule_in(tx.as_mut(), &object, input, context)
            .await?;
        tx.commit().await?;
        Ok(rule)
    }

    /// Makes `object`'s rule named as `input` match it in the caller's
    /// transaction, adding it when missing, with its evidence. Answers the
    /// rule unchanged when nothing differs.
    pub(crate) async fn set_rule_in(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        input: CreateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        let name = input.name.trim().to_owned();
        let Some(mut rule) = tx
            .validation_rules(object.id)
            .await?
            .into_iter()
            .find(|rule| rule.name == name)
        else {
            return self.insert_rule_in(tx, object, input, context).await;
        };
        let description = input
            .description
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty());
        let message = input.message.trim().to_owned();
        let error_field = input.error_field.filter(|field| !field.is_empty());
        let active = input.active.unwrap_or(true);
        if rule.description == description
            && rule.condition == input.condition
            && rule.message == message
            && rule.error_field == error_field
            && rule.active == active
        {
            return Ok(rule);
        }
        let expected = rule.version;
        rule.description = description;
        rule.condition = input.condition;
        rule.message = message;
        rule.error_field = error_field;
        rule.active = active;
        // Checked against the fields the author reads (G5): the rule runs
        // with every field, and its outcome would reveal a hidden one.
        let all = rule_objects(tx, object).await?;
        let objects = self.authored_objects(tx, all).await?;
        let base = objects
            .get(&object.id)
            .ok_or(ObjectError::Invariant)?
            .clone();
        let mut issues = check_rule(&rule, &base, &objects);
        if issues.is_empty() {
            issues = self.check_counting(tx, &rule, &base, &objects).await?;
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        rule.version += 1;
        rule.updated_at = Utc::now();
        rule.updated_by = Some(self.caller().user_id());
        if !tx.update_validation_rule(&rule, expected).await? {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(tx, context, Change::RuleUpdated(object, &rule))
            .await?;
        Ok(rule)
    }

    /// Removes `object`'s rule `name` in the caller's transaction, with its
    /// evidence; false when there is no such rule.
    pub(crate) async fn drop_rule_in(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        name: &str,
        context: MutationContext,
    ) -> Result<bool, ObjectError> {
        let Some(rule) = tx
            .validation_rules(object.id)
            .await?
            .into_iter()
            .find(|rule| rule.name == name)
        else {
            return Ok(false);
        };
        if !tx.delete_validation_rule(rule.id, rule.version).await? {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(tx, context, Change::RuleDeleted(object, &rule))
            .await?;
        Ok(true)
    }

    /// Removes a rule an earlier import added whose limit the source no
    /// longer has, on any active object; false when there is no such rule.
    /// Only the kernel's migrator may call it.
    pub async fn remove_imported_validation_rule(
        &self,
        api_name: &str,
        name: &str,
        context: MutationContext,
    ) -> Result<bool, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = imported_object(tx.as_mut(), api_name).await?;
        let removed = self
            .drop_rule_in(tx.as_mut(), &object, name, context)
            .await?;
        tx.commit().await?;
        Ok(removed)
    }

    /// The object's validation rules, in any status of the object, for a
    /// migration to compare with the source. Only the kernel's migrator may
    /// read them.
    pub async fn imported_validation_rules(
        &self,
        api_name: &str,
    ) -> Result<Vec<ValidationRule>, ObjectError> {
        if !self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let object = tx
            .object_by_api_name(api_name)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let rules = tx.validation_rules(object.id).await?;
        tx.commit().await?;
        Ok(rules)
    }

    async fn insert_rule_in(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        input: CreateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        if tx.validation_rules(object.id).await?.len() >= RULES_PER_OBJECT_MAX {
            return Err(ObjectError::invalid(
                "name",
                "rules.limit_reached",
                format!("an object can have at most {RULES_PER_OBJECT_MAX} validation rules"),
            ));
        }
        let now = Utc::now();
        let actor = Some(self.caller().user_id());
        let rule = ValidationRule {
            id: Uuid::now_v7(),
            object_id: object.id,
            name: input.name.trim().to_owned(),
            description: input
                .description
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
            condition: input.condition,
            message: input.message.trim().to_owned(),
            error_field: input.error_field.filter(|field| !field.is_empty()),
            active: input.active.unwrap_or(true),
            owner_plugin: None,
            version: 1,
            created_at: now,
            created_by: actor,
            updated_at: now,
            updated_by: actor,
        };
        // Checked against the fields the author reads (G5): the rule runs
        // with every field, and its outcome would reveal a hidden one.
        let all = rule_objects(tx, object).await?;
        let objects = self.authored_objects(tx, all).await?;
        let base = objects
            .get(&object.id)
            .ok_or(ObjectError::Invariant)?
            .clone();
        let mut issues = check_rule(&rule, &base, &objects);
        if issues.is_empty() {
            issues = self.check_counting(tx, &rule, &base, &objects).await?;
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        tx.insert_validation_rule(&rule).await?;
        self.record_change(tx, context, Change::RuleCreated(object, &rule))
            .await?;
        Ok(rule)
    }

    pub async fn update_validation_rule(
        &self,
        api_name: &str,
        rule_name: &str,
        input: UpdateValidationRule,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        let mut tx = self.begin().await?;
        // Serialised with field deletion, which checks what depends on a field.
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let mut rule = tx
            .validation_rules(object.id)
            .await?
            .into_iter()
            .find(|rule| rule.name == rule_name)
            .ok_or(ObjectError::NotFound)?;
        if rule.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        // A plugin's rule follows its manifest: the workspace may only
        // turn it off and on.
        if rule.owner_plugin.is_some()
            && (input.description.is_some()
                || input.condition.is_some()
                || input.message.is_some()
                || input.error_field.is_some())
        {
            return Err(ObjectError::Conflict(crate::service::PLUGIN_OWNED));
        }
        // Switching a plugin's rule off or on is an administrator's
        // decision: customising the object is not enough.
        if rule.owner_plugin.is_some() && input.active.is_some() && !self.caller().can_manage() {
            return Err(ObjectError::PermissionDenied);
        }
        if let Some(description) = input.description {
            rule.description = description
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty());
        }
        if let Some(condition) = input.condition {
            rule.condition = condition;
        }
        if let Some(message) = input.message {
            rule.message = message.trim().to_owned();
        }
        if let Some(error_field) = input.error_field {
            rule.error_field = error_field.filter(|field| !field.is_empty());
        }
        if let Some(active) = input.active {
            rule.active = active;
        }
        // Checked against the fields the author reads (G5).
        let all = rule_objects(tx.as_mut(), &object).await?;
        let objects = self.authored_objects(tx.as_mut(), all).await?;
        let base = objects
            .get(&object.id)
            .ok_or(ObjectError::Invariant)?
            .clone();
        let mut issues = check_rule(&rule, &base, &objects);
        if issues.is_empty() {
            issues = self
                .check_counting(tx.as_mut(), &rule, &base, &objects)
                .await?;
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        rule.version += 1;
        rule.updated_at = Utc::now();
        rule.updated_by = Some(self.caller().user_id());
        if !tx
            .update_validation_rule(&rule, input.expected_version)
            .await?
        {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(tx.as_mut(), context, Change::RuleUpdated(&object, &rule))
            .await?;
        tx.commit().await?;
        Ok(rule)
    }

    pub async fn delete_validation_rule(
        &self,
        api_name: &str,
        rule_name: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<ValidationRule, ObjectError> {
        let mut tx = self.begin_source().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let rule = tx
            .validation_rules(object.id)
            .await?
            .into_iter()
            .find(|rule| rule.name == rule_name)
            .ok_or(ObjectError::NotFound)?;
        if rule.owner_plugin.is_some() {
            return Err(ObjectError::Conflict(crate::service::PLUGIN_OWNED));
        }
        if rule.version != expected_version
            || !tx.delete_validation_rule(rule.id, expected_version).await?
        {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(tx.as_mut(), context, Change::RuleDeleted(&object, &rule))
            .await?;
        tx.commit().await?;
        Ok(rule)
    }
}

impl ObjectService {
    /// Brings the validation rules a plugin keeps on `object` in line with
    /// its declaration, in the installation's transaction: declared rules
    /// are added or changed to match, keeping whether the workspace turned
    /// them off, and the plugin's rules it no longer declares are deleted.
    /// A rule of the same name the workspace made itself is left alone, and
    /// so is a declaration past the object's limit. A condition that does
    /// not compile against the installed objects refuses the installation.
    pub(crate) async fn put_plugin_validation_rules(
        &self,
        tx: &mut dyn ObjectTx,
        (plugin_id, dependencies): (&str, &[&str]),
        object: &ObjectDefinition,
        declared: &plugin_contract::ObjectDecl,
        context: MutationContext,
        installed: &mut crate::PluginObjectsInstalled,
    ) -> Result<(), ObjectError> {
        let existing = tx.validation_rules(object.id).await?;
        for stale in existing.iter().filter(|rule| {
            rule.owner_plugin.as_deref() == Some(plugin_id)
                && !declared
                    .validation_rules
                    .iter()
                    .any(|decl| decl.name == rule.name)
        }) {
            if !tx.delete_validation_rule(stale.id, stale.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            self.record_change(tx, context, Change::RuleDeleted(object, stale))
                .await?;
        }
        if declared.validation_rules.is_empty() {
            return Ok(());
        }
        let mut count = existing
            .iter()
            .filter(|rule| {
                rule.owner_plugin.as_deref() != Some(plugin_id)
                    || declared
                        .validation_rules
                        .iter()
                        .any(|decl| decl.name == rule.name)
            })
            .count();
        let objects = rule_objects(tx, object).await?;
        let base = objects
            .get(&object.id)
            .ok_or(ObjectError::Invariant)?
            .clone();
        let now = Utc::now();
        let actor = Some(self.caller().user_id());
        let mut names: std::collections::BTreeSet<String> = existing
            .iter()
            .map(|rule| rule.name.clone())
            .chain(
                declared
                    .validation_rules
                    .iter()
                    .map(|decl| decl.name.clone()),
            )
            .collect();
        for decl in &declared.validation_rules {
            let path = format!("{}/validation_rules/{}", declared.name, decl.name);
            let mut current = existing.iter().find(|rule| rule.name == decl.name);
            let theirs = current.filter(|rule| rule.owner_plugin.as_deref() != Some(plugin_id));
            // A full object keeps a new rule out: skipped, and audited.
            if (current.is_none() || theirs.is_some()) && count >= RULES_PER_OBJECT_MAX {
                self.audit_declaration(
                    tx,
                    crate::plugin_objects::VALIDATION_RULE_DECLARATION_SKIPPED,
                    object,
                    ("rule", &decl.name),
                    serde_json::json!({"plugin": plugin_id, "reason": "rules.limit_reached"}),
                    context,
                )
                .await?;
                installed.skipped.push(path);
                continue;
            }
            // A workspace rule of the plugin's name keeps checking under a
            // free one, and the plugin's rule is installed as declared.
            if let Some(theirs) = theirs {
                let Some(free) =
                    crate::plugin_objects::free_name(&theirs.name, |name| names.contains(name))
                else {
                    return Err(ObjectError::Invariant);
                };
                let mut kept = theirs.clone();
                kept.name = free.clone();
                kept.version = theirs.version + 1;
                kept.updated_at = now;
                kept.updated_by = actor;
                if !tx.delete_validation_rule(theirs.id, theirs.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                tx.insert_validation_rule(&kept).await?;
                self.audit_declaration(
                    tx,
                    crate::plugin_objects::VALIDATION_RULE_RENAMED,
                    object,
                    ("rule", &decl.name),
                    serde_json::json!({"plugin": plugin_id, "renamed_to": free}),
                    context,
                )
                .await?;
                names.insert(free);
                installed.renamed.push(path);
                current = None;
            }
            let mut rule = ValidationRule {
                id: current.map_or_else(Uuid::now_v7, |rule| rule.id),
                object_id: object.id,
                name: decl.name.clone(),
                description: decl
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                condition: decl.condition.clone(),
                message: decl.message.trim().to_owned(),
                error_field: decl.error_field.as_deref().map(|field| {
                    if field == "name" {
                        field.to_owned()
                    } else {
                        format!("{plugin_id}:{field}")
                    }
                }),
                active: current.is_none_or(|rule| rule.active),
                owner_plugin: Some(plugin_id.to_owned()),
                version: current.map_or(1, |rule| rule.version),
                created_at: current.map_or(now, |rule| rule.created_at),
                created_by: current.map_or(actor, |rule| rule.created_by),
                updated_at: now,
                updated_by: actor,
            };
            let mut issues = check_rule(&rule, &base, &objects);
            if issues.is_empty() {
                issues = counting_outside(&rule, &base, &objects, plugin_id, dependencies);
            }
            if !issues.is_empty() {
                return Err(ObjectError::Validation(
                    issues
                        .into_iter()
                        .map(|issue| ValidationIssue {
                            field: format!(
                                "{}/validation_rules/{}/{}",
                                declared.name, decl.name, issue.field
                            ),
                            ..issue
                        })
                        .collect(),
                ));
            }
            match current {
                None => {
                    tx.insert_validation_rule(&rule).await?;
                    count += 1;
                    self.record_change(tx, context, Change::RuleCreated(object, &rule))
                        .await?;
                }
                Some(current) => {
                    let unchanged = current.description == rule.description
                        && current.condition == rule.condition
                        && current.message == rule.message
                        && current.error_field == rule.error_field;
                    if unchanged {
                        continue;
                    }
                    rule.version = current.version + 1;
                    if !tx.update_validation_rule(&rule, current.version).await? {
                        return Err(ObjectError::VersionConflict);
                    }
                    self.record_change(tx, context, Change::RuleUpdated(object, &rule))
                        .await?;
                }
            }
        }
        Ok(())
    }
}

/// An object an import writes metadata to: active, which takes in
/// suspended and dormant objects.
async fn imported_object(
    tx: &mut dyn ObjectTx,
    api_name: &str,
) -> Result<ObjectDefinition, ObjectError> {
    tx.object_by_api_name(api_name)
        .await?
        .filter(|object| object.status == crate::DefinitionStatus::Active)
        .ok_or(ObjectError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::valid_name;

    #[test]
    fn rule_names_are_short_lowercase_identifiers() {
        assert!(valid_name("amount_positive"));
        assert!(valid_name("r2"));
        for name in [
            "",
            "Amount",
            "2fast",
            "with-dash",
            "custom:x",
            &"a".repeat(64),
        ] {
            assert!(!valid_name(name), "{name}");
        }
    }
}
