//! Guided creates a plugin declares (ADR 0046).
//!
//! `[[guided_creates]]` in `plugin.toml` describes a step-by-step journey
//! that makes one of the plugin's records, and the records around it, in
//! one composite at the end. The declaration is inert data: its steps are
//! the platform's own kinds, it runs no code, and it grants nothing. Every
//! step is checked as the member who runs it, so a guided create can never
//! set a value the member could not set by hand.
//!
//! What the contract can check from the text, it checks here: names,
//! labels, limits, each step's shape for its kind, the plugin's own
//! objects and fields, that other objects are its dependencies', the
//! create options each step names, and the references in `sets` and in
//! create options. Whether a dependency declares what a step names is
//! checked when a workspace enables the plugin, where its objects are
//! known.
//!
//! References are written as composite operations write them
//! (`@{reference.part}`, ADR 0023):
//!
//! - in a step's `sets`, `@{<step>.id}` or `@{<step>.<field>}` names what
//!   that step, or an earlier one, picked or made;
//! - in a create option's record `values`, `@{<record>.id}` names a record
//!   made earlier in the same option.
//!
//! An `optional_record` step with a `main_field` makes its record after the
//! record being made, with that lookup pointing at it; no step's `sets`
//! may name it, since it does not exist yet when the main record is made.

use crate::objects::{valid_object_name, ObjectDecl, ObjectFieldType};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Guided creates per plugin.
pub const MAX_PLUGIN_GUIDED_CREATES: usize = 8;
/// Steps per guided create, the review included.
pub const MAX_GUIDED_STEPS: usize = 8;
/// Create options a step offers.
pub const MAX_STEP_CREATE_OPTIONS: usize = 4;
/// Objects a `pick_or_create` step searches.
pub const MAX_STEP_OBJECTS: usize = 4;
/// Fields a step asks for.
pub const MAX_STEP_FIELDS: usize = 12;
/// Records one create option makes.
pub const MAX_OPTION_RECORDS: usize = 4;
/// Records a guided create makes in all, so it always fits in one
/// composite (25 operations, ADR 0023).
pub const MAX_GUIDED_RECORDS: usize = 10;
/// Characters in a label or a step's title.
pub const MAX_GUIDED_LABEL: usize = 80;
/// Characters in a literal value a create option sets.
pub const MAX_GUIDED_VALUE: usize = 255;

/// A guided create a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GuidedCreateDecl {
    /// Unique per plugin: `[a-z][a-z0-9_]*`. Its id is
    /// `<plugin id>:<name>`; it is never shown.
    pub name: String,
    /// What the journey is called where New is offered ("New request").
    pub label: String,
    /// The record it makes: one of the plugin's own objects.
    pub object: String,
    /// The steps, in order. A `review` step is added last if not declared.
    pub steps: Vec<GuidedStepDecl>,
    /// The create options its steps offer, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub create_options: Vec<CreateOptionDecl>,
}

/// One step of a guided create.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GuidedStepDecl {
    /// Unique in the guided create; what references call the step.
    pub name: String,
    pub kind: GuidedStepKind,
    /// The step's heading ("Who is the customer?").
    pub title: String,
    /// `pick_or_create`: the objects it searches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// `place` and `optional_record`: the object it finds or makes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// `place`: the object's address field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_field: Option<String>,
    /// `place`: the relationship object that links the place to the
    /// customer, made with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relationship: Option<StepRelationshipDecl>,
    /// `fields`: fields of the record being made; `optional_record`:
    /// fields of the optional record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// `pick_or_create`: the create options it offers, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub create_options: Vec<String>,
    /// Fields of the record being made, set from what this step or an
    /// earlier one picked or made.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sets: BTreeMap<String, String>,
    /// Fields of the record being made that the step asks for instead
    /// when one of its objects is not in service in the workspace.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_fields: Vec<String>,
    /// `optional_record`: the optional record's lookup to the record being
    /// made. The optional record is then made after it and points at it;
    /// it is one of the plugin's own objects (a project's first task).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_field: Option<String>,
}

/// The step kinds the platform runs. A plugin combines them; it cannot add
/// its own.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum GuidedStepKind {
    PickOrCreate,
    Place,
    Fields,
    OptionalRecord,
    Review,
}

impl GuidedStepKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PickOrCreate => "pick_or_create",
            Self::Place => "place",
            Self::Fields => "fields",
            Self::OptionalRecord => "optional_record",
            Self::Review => "review",
        }
    }
}

/// The relationship a `place` step makes between the place and the
/// customer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StepRelationshipDecl {
    pub object: String,
    /// The relationship's roles field, asked as "how they relate".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_field: Option<String>,
    /// The place's primary contact field, offered when it is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_field: Option<String>,
}

/// A small template a `pick_or_create` step offers: the member sees one
/// form, and the records are made together.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CreateOptionDecl {
    /// Unique in the guided create.
    pub name: String,
    /// What the option is called ("New individual").
    pub label: String,
    /// The records it makes, in order.
    pub records: Vec<CreateRecordDecl>,
}

/// One record a create option makes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CreateRecordDecl {
    /// Unique in the option; what references call the record.
    pub name: String,
    pub object: String,
    /// Fields the member is asked for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// Fields set without asking: a literal, or `@{<record>.id}` for a
    /// record made earlier in the option.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
}

/// Why a guided create declaration was refused, naming it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuidedCreateIssue {
    pub guided_create: String,
    pub reason: &'static str,
}

/// What a guided create may name: the plugin's own objects, and its
/// dependencies'.
pub struct GuidedScope<'a> {
    pub plugin_id: &'a str,
    pub objects: &'a [ObjectDecl],
    /// The plugin's dependencies and optional dependencies, by id.
    pub dependencies: Vec<&'a str>,
}

/// A reference written `@{<source>.<part>}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuidedRef<'a> {
    pub source: &'a str,
    pub part: &'a str,
}

/// Reads a whole-string reference; `None` when the text is not one.
pub fn parse_reference(text: &str) -> Option<GuidedRef<'_>> {
    let inner = text.strip_prefix("@{")?.strip_suffix('}')?;
    let (source, part) = inner.split_once('.')?;
    (valid_object_name(source) && valid_object_name(part)).then_some(GuidedRef { source, part })
}

enum Named<'a> {
    Own(&'a ObjectDecl),
    Dependency,
}

fn resolve<'a>(name: &str, scope: &GuidedScope<'a>) -> Result<Named<'a>, &'static str> {
    let (plugin, short) = match name.split_once(':') {
        Some((plugin, short)) => (plugin, short),
        None => (scope.plugin_id, name),
    };
    if !valid_object_name(short) {
        return Err("a guided create names objects by valid names");
    }
    if plugin == scope.plugin_id {
        scope
            .objects
            .iter()
            .find(|object| object.name == short)
            .map(Named::Own)
            .ok_or("a guided create names an object the plugin does not declare")
    } else if scope.dependencies.contains(&plugin) {
        Ok(Named::Dependency)
    } else {
        Err("a guided create may name only the plugin's own objects, or its dependencies'")
    }
}

fn has_field(object: &ObjectDecl, field: &str) -> bool {
    field == "name" || object.fields.iter().any(|declared| declared.name == field)
}

fn field_type(object: &ObjectDecl, field: &str) -> Option<ObjectFieldType> {
    object
        .fields
        .iter()
        .find(|declared| declared.name == field)
        .map(|declared| declared.field_type)
}

/// Checks fields asked of, or set on, an object: valid names, no
/// duplicates, and declared when the object is the plugin's own.
fn check_fields<'n>(
    fields: impl IntoIterator<Item = &'n str>,
    object: &Named<'_>,
) -> Result<(), &'static str> {
    let mut seen = BTreeSet::new();
    for field in fields {
        if !valid_object_name(field) {
            return Err("a guided create names fields by valid names");
        }
        if !seen.insert(field) {
            return Err("a guided create names a field twice in one place");
        }
        if let Named::Own(declared) = object {
            if !has_field(declared, field) {
                return Err("a guided create names a field its object does not declare");
            }
        }
    }
    Ok(())
}

fn check_label(text: &str, reason: &'static str) -> Result<(), &'static str> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_GUIDED_LABEL {
        Err(reason)
    } else {
        Ok(())
    }
}

/// Checks one create option, returning how many records it makes.
fn check_option(option: &CreateOptionDecl, scope: &GuidedScope<'_>) -> Result<usize, &'static str> {
    if !valid_object_name(&option.name) {
        return Err("a create option's name must be a valid name");
    }
    check_label(
        &option.label,
        "a create option's label must have 1 to 80 characters",
    )?;
    if option.records.is_empty() || option.records.len() > MAX_OPTION_RECORDS {
        return Err("a create option makes 1 to 4 records");
    }
    let mut made = BTreeSet::new();
    for record in &option.records {
        if !valid_object_name(&record.name) {
            return Err("a create option's record must have a valid name");
        }
        let object = resolve(&record.object, scope)?;
        if record.fields.len() > MAX_STEP_FIELDS {
            return Err("a create option's record asks for at most 12 fields");
        }
        check_fields(
            record
                .fields
                .iter()
                .chain(record.values.keys())
                .map(String::as_str),
            &object,
        )?;
        for value in record.values.values() {
            if value.starts_with("@{") {
                let Some(reference) = parse_reference(value) else {
                    return Err("a create option's reference is written @{record.id}");
                };
                if reference.part != "id" || !made.contains(reference.source) {
                    return Err(
                        "a create option's reference names the id of a record made earlier in the option",
                    );
                }
            } else if value.chars().count() > MAX_GUIDED_VALUE {
                return Err("a create option's value has at most 255 characters");
            }
        }
        if !made.insert(record.name.as_str()) {
            return Err("duplicate record name in a create option");
        }
    }
    Ok(option.records.len())
}

/// Checks a plugin's guided create declarations.
pub fn validate_guided_creates(
    guided: &[GuidedCreateDecl],
    scope: &GuidedScope<'_>,
) -> Result<(), GuidedCreateIssue> {
    if guided.len() > MAX_PLUGIN_GUIDED_CREATES {
        return Err(GuidedCreateIssue {
            guided_create: String::new(),
            reason: "a plugin may declare at most 8 guided creates",
        });
    }
    let mut names = BTreeSet::new();
    for declared in guided {
        let issue = |reason| GuidedCreateIssue {
            guided_create: declared.name.clone(),
            reason,
        };
        if !valid_object_name(&declared.name) {
            return Err(issue(
                "a guided create's name must be a lowercase letter followed by lowercase letters, digits or single underscores, up to 63",
            ));
        }
        if !names.insert(declared.name.as_str()) {
            return Err(issue("duplicate guided create name"));
        }
        validate_one(declared, scope).map_err(issue)?;
    }
    Ok(())
}

fn validate_one(declared: &GuidedCreateDecl, scope: &GuidedScope<'_>) -> Result<(), &'static str> {
    check_label(
        &declared.label,
        "a guided create's label must have 1 to 80 characters",
    )?;
    let main = match resolve(&declared.object, scope)? {
        Named::Own(object) => object,
        Named::Dependency => {
            return Err("a guided create makes one of the plugin's own objects");
        }
    };
    if declared.steps.is_empty() || declared.steps.len() > MAX_GUIDED_STEPS {
        return Err("a guided create has 1 to 8 steps");
    }

    let mut options = BTreeMap::new();
    for option in &declared.create_options {
        let records = check_option(option, scope)?;
        if options.insert(option.name.as_str(), records).is_some() {
            return Err("duplicate create option name");
        }
    }

    let mut steps = BTreeMap::new();
    let mut used_options = BTreeSet::new();
    let mut set_fields = BTreeSet::new();
    // The record being made, plus what each step may make.
    let mut records = 1_usize;
    let last = declared.steps.len() - 1;
    for (index, step) in declared.steps.iter().enumerate() {
        if !valid_object_name(&step.name) {
            return Err("a step's name must be a valid name");
        }
        if steps.insert(step.name.as_str(), step).is_some() {
            return Err("duplicate step name");
        }
        check_label(&step.title, "a step's title must have 1 to 80 characters")?;
        records += check_step_shape(step, index == last, main, scope)?;
        let mut largest = 0;
        for name in &step.create_options {
            let Some(made) = options.get(name.as_str()) else {
                return Err("a step names a create option the guided create does not declare");
            };
            if !used_options.insert(name.as_str()) {
                return Err("a create option is offered by one step only");
            }
            largest = largest.max(*made);
        }
        records += largest;

        check_fields(
            step.fallback_fields.iter().map(String::as_str),
            &Named::Own(main),
        )?;
        for (field, value) in &step.sets {
            if !valid_object_name(field) || !has_field(main, field) {
                return Err("a step sets a field the record being made does not declare");
            }
            if !matches!(
                field_type(main, field),
                Some(ObjectFieldType::Lookup | ObjectFieldType::RelatedTo)
            ) {
                return Err("a step sets only lookup and related-to fields");
            }
            if !set_fields.insert(field.as_str()) {
                return Err("two steps set the same field");
            }
            let Some(reference) = parse_reference(value) else {
                return Err("a step's sets are written @{step.id} or @{step.field}");
            };
            let Some(source) = steps.get(reference.source) else {
                return Err("a step's sets name this step or an earlier one");
            };
            if matches!(source.kind, GuidedStepKind::Fields | GuidedStepKind::Review) {
                return Err("a step's sets name a step that picks or makes a record");
            }
            if source.main_field.is_some() {
                return Err("a step's sets name a record made after the one being made");
            }
            if reference.part != "id" {
                check_reference_field(source, reference.part, scope)?;
            }
        }
    }
    if used_options.len() != options.len() {
        return Err("every create option is offered by a step");
    }
    if declared
        .steps
        .iter()
        .all(|step| step.kind == GuidedStepKind::Review)
    {
        return Err("a guided create has a step besides the review");
    }
    if records > MAX_GUIDED_RECORDS {
        return Err("a guided create makes at most 10 records");
    }
    Ok(())
}

/// Checks that a reference's field is declared by what its step picks or
/// makes. A step over the plugin's own objects is checked here; one that
/// may pick a dependency's object is checked when the plugin is enabled.
fn check_reference_field(
    source: &GuidedStepDecl,
    field: &str,
    scope: &GuidedScope<'_>,
) -> Result<(), &'static str> {
    let mut declared = false;
    for object in source.objects.iter().chain(source.object.iter()) {
        match resolve(object, scope)? {
            Named::Dependency => return Ok(()),
            Named::Own(own) => declared |= has_field(own, field),
        }
    }
    if declared {
        Ok(())
    } else {
        Err("a step's sets name a field its step's object does not declare")
    }
}

/// Whether `field` of `object` is a lookup to `main`, the plugin's object
/// being made.
fn links_to(object: &ObjectDecl, field: &str, plugin_id: &str, main: &ObjectDecl) -> bool {
    let qualified = format!("{plugin_id}:{}", main.name);
    object.fields.iter().any(|declared| {
        declared.name == field
            && declared.field_type == ObjectFieldType::Lookup
            && declared
                .reference_object
                .as_deref()
                .is_some_and(|target| target == qualified || target == main.name)
    })
}

/// Checks a step's shape for its kind, returning how many records the
/// step itself may make besides its create options.
fn check_step_shape(
    step: &GuidedStepDecl,
    is_last: bool,
    main: &ObjectDecl,
    scope: &GuidedScope<'_>,
) -> Result<usize, &'static str> {
    let only = |objects: bool, object: bool, place: bool, fields: bool, options: bool| {
        let unexpected = (!objects && !step.objects.is_empty())
            || (!object && step.object.is_some())
            || (!place && (step.address_field.is_some() || step.relationship.is_some()))
            || (!fields && !step.fields.is_empty())
            || (!options && !step.create_options.is_empty());
        if unexpected {
            Err("a step declares something its kind does not take")
        } else {
            Ok(())
        }
    };
    if step.main_field.is_some() && step.kind != GuidedStepKind::OptionalRecord {
        return Err("a step declares something its kind does not take");
    }
    match step.kind {
        GuidedStepKind::PickOrCreate => {
            only(true, false, false, false, true)?;
            if step.objects.is_empty() || step.objects.len() > MAX_STEP_OBJECTS {
                return Err("a pick_or_create step searches 1 to 4 objects");
            }
            if step.create_options.len() > MAX_STEP_CREATE_OPTIONS {
                return Err("a step offers at most 4 create options");
            }
            let mut seen = BTreeSet::new();
            for object in &step.objects {
                resolve(object, scope)?;
                if !seen.insert(object.as_str()) {
                    return Err("a step names an object twice");
                }
            }
            Ok(0)
        }
        GuidedStepKind::Place => {
            only(false, true, true, false, false)?;
            let (Some(object), Some(address)) = (&step.object, &step.address_field) else {
                return Err("a place step names its object and address field");
            };
            let named = resolve(object, scope)?;
            check_fields([address.as_str()], &named)?;
            if let Named::Own(declared) = named {
                if field_type(declared, address) != Some(ObjectFieldType::Address) {
                    return Err("a place step's address field is an address field");
                }
            }
            let mut made = 1;
            if let Some(relationship) = &step.relationship {
                let related = resolve(&relationship.object, scope)?;
                check_fields(relationship.role_field.as_deref(), &related)?;
                check_fields(
                    relationship.primary_field.as_deref(),
                    &resolve(object, scope)?,
                )?;
                made += 1;
            }
            Ok(made)
        }
        GuidedStepKind::Fields => {
            only(false, false, false, true, false)?;
            if step.fields.is_empty() || step.fields.len() > MAX_STEP_FIELDS {
                return Err("a fields step asks for 1 to 12 fields");
            }
            if !step.sets.is_empty() || !step.fallback_fields.is_empty() {
                return Err("a fields step asks for fields; it sets none and has no fallback");
            }
            check_fields(step.fields.iter().map(String::as_str), &Named::Own(main))?;
            Ok(0)
        }
        GuidedStepKind::OptionalRecord => {
            only(false, true, false, true, false)?;
            let Some(object) = &step.object else {
                return Err("an optional_record step names its object");
            };
            let named = resolve(object, scope)?;
            if step.fields.len() > MAX_STEP_FIELDS {
                return Err("an optional_record step asks for at most 12 fields");
            }
            check_fields(step.fields.iter().map(String::as_str), &named)?;
            match &step.main_field {
                // Without a link, it is an optional dependency's record,
                // offered while that object is in service.
                None if matches!(named, Named::Own(_)) => {
                    return Err("an optional_record step makes another plugin's object, or links its own to the record being made");
                }
                None => {}
                Some(field) => {
                    check_fields([field.as_str()], &named)?;
                    if step.fields.contains(field) {
                        return Err("an optional_record step sets its main_field itself; it does not ask for it");
                    }
                    if !step.sets.is_empty() {
                        return Err("an optional_record step made after the record being made sets none of its fields");
                    }
                    // A dependency cannot point at its dependent's objects,
                    // so the record is always one of the plugin's own.
                    let Named::Own(declared) = named else {
                        return Err("an optional_record step's main_field is a lookup to the record being made");
                    };
                    if !links_to(declared, field, scope.plugin_id, main) {
                        return Err("an optional_record step's main_field is a lookup to the record being made");
                    }
                }
            }
            Ok(1)
        }
        GuidedStepKind::Review => {
            only(false, false, false, false, false)?;
            if !is_last {
                return Err("the review step is last");
            }
            if !step.sets.is_empty() || !step.fallback_fields.is_empty() {
                return Err("a step declares something its kind does not take");
            }
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_read_whole() {
        assert_eq!(
            parse_reference("@{customer.account}"),
            Some(GuidedRef {
                source: "customer",
                part: "account"
            })
        );
        assert_eq!(parse_reference("see @{customer.id}"), None);
        assert_eq!(parse_reference("@{customer}"), None);
        assert_eq!(parse_reference("@{Customer.id}"), None);
        assert_eq!(parse_reference("@{customer.id"), None);
    }
}
