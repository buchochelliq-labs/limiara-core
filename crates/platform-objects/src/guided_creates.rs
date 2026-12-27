//! Guided creates for one member (ADR 0046 §6 and §8).
//!
//! A plugin's manifest may declare guided creates (`[[guided_creates]]`,
//! see `plugin_contract::guided`): step-by-step journeys that make one of
//! its records and the records around it. A guided create grants nothing.
//! [`ObjectService::resolve_guided_creates`] turns the declarations of the
//! plugins a workspace has into what the caller may use, inside the engine
//! that decides every write:
//!
//! - **A guided create is offered only to members who may create its
//!   object**, which must be in service and belong to the plugin. Others
//!   never learn it exists, and use the full form as they always have.
//! - **Every name is an API name**: objects and fields as the record API
//!   takes them, so the shell sends what it is given.
//! - **Fields are asked only when the member may edit them.** A field the
//!   workspace does not have, or one the member may not edit, is left out
//!   of every step and create option.
//! - **A step whose objects are not all in service asks its fallback
//!   fields instead**, as a `fields` step marked `fallback`. A step whose
//!   objects are in service but which the member cannot use is left out.
//! - **A create option is offered only when the member may create every
//!   record it makes and set every value it sets.**
//! - **A step's `sets` are kept only when the member may edit the field
//!   and the step they name is offered** (and, for a field of what it
//!   picked, when the member may read that field).
//! - **A guided create with nothing left to ask is left out whole**: the
//!   member goes to the full form.
//!
//! The review step is served as declared; the shell adds one when the
//! plugin does not declare it.
//!
//! [`ObjectService::check_plugin_guided_creates`] runs when a workspace
//! enables a plugin, where its dependencies' objects are known: it reports
//! the objects and fields of dependencies that the workspace does not
//! have. They are left out for every member; enabling goes ahead.

use crate::access::ObjectAccess;
use crate::model::{AccessFlags, ObjectDefinition};
use crate::service::ObjectService;
use crate::store::ObjectTx;
use crate::{FieldAccess, ObjectError};
use plugin_contract::guided::parse_reference;
use plugin_contract::languages::Language;
use plugin_contract::{
    CreateOptionDecl, GuidedCreateDecl, GuidedStepDecl, GuidedStepKind, Manifest,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// A guided create names a dependency's object or field the workspace does
/// not have.
pub const PLUGIN_GUIDED_CREATE_UNRESOLVED: &str = "guided_creates.plugin_guided_create_unresolved";

/// A guided create as one member may use it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedGuidedCreate {
    /// `<plugin>:<name>`.
    pub id: String,
    pub plugin: String,
    pub label: String,
    /// The object it makes, by API name.
    pub object: String,
    /// The steps the member is shown, in order.
    pub steps: Vec<ResolvedGuidedStep>,
}

/// One step, resolved for the member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedGuidedStep {
    pub name: String,
    /// `pick_or_create`, `place`, `fields`, `optional_record` or `review`.
    pub kind: &'static str,
    pub title: String,
    /// `pick_or_create`: the objects it searches, those the member reads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// `place` and `optional_record`: the object it finds or makes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    /// `place`: the object's address field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address_field: Option<String>,
    /// `place`: whether the member may make a new place.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub can_create: bool,
    /// `place`: the relationship made with the place, when the member may
    /// create it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relationship: Option<ResolvedRelationship>,
    /// The fields asked: of the record being made for `fields`, of the
    /// optional record for `optional_record`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// `pick_or_create`: the create options the member may use.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub create_options: Vec<ResolvedCreateOption>,
    /// Fields of the record being made, set from what a step picked or
    /// made.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<ResolvedSet>,
    /// `optional_record`: the optional record's lookup to the record being
    /// made, when it is made after it and points at it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_field: Option<String>,
    /// The step asks its fallback fields because one of its objects is
    /// not in service.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub fallback: bool,
}

/// The relationship a `place` step makes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedRelationship {
    pub object: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role_field: Option<String>,
    /// The place's primary contact field, set when it is empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_field: Option<String>,
}

/// One field of the record being made, set from a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedSet {
    /// The field set, by API name.
    pub field: String,
    /// The step whose record it comes from.
    pub step: String,
    /// What the manifest reads from that step's record: `id`, or a name
    /// that is either a field of the record or, for a step that makes
    /// several records, the name of one of them (`@{customer.account}`).
    pub part: String,
    /// The field whose value is used, by API name, for each object the
    /// step's record may be of (by API name), where the member may read it.
    /// Empty for the record's own id.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub from_fields: BTreeMap<String, String>,
}

/// A create option the member may use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedCreateOption {
    pub name: String,
    pub label: String,
    pub records: Vec<ResolvedCreateRecord>,
}

/// One record a create option makes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedCreateRecord {
    pub name: String,
    pub object: String,
    /// The fields asked, those the member may edit.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// Fields set without asking, by API name: a literal, or
    /// `@{<record>.id}` for a record made earlier in the option.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
}

/// What [`ObjectService::check_plugin_guided_creates`] could not find.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginGuidedCreateIssue {
    pub guided_create: String,
    /// The object, or `<object>.<field>`, by API name.
    pub item: String,
    pub code: &'static str,
}

/// `name` as an API name: the plugin's own objects are qualified with its
/// id.
fn object_api(plugin: &str, name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("{plugin}:{name}")
    }
}

/// A field of an object a plugin declares, by API name: the record's name
/// is `name`; every other field is qualified with the object's plugin.
fn field_api(object_api: &str, field: &str) -> String {
    if field == "name" {
        return field.to_owned();
    }
    let plugin = object_api.split_once(':').map_or("", |(plugin, _)| plugin);
    format!("{plugin}:{field}")
}

/// An object's name without its plugin.
fn local_name(api_name: &str) -> &str {
    api_name.split_once(':').map_or(api_name, |(_, name)| name)
}

fn owner_of(api_name: &str) -> &str {
    api_name.split_once(':').map_or("", |(plugin, _)| plugin)
}

/// An object in service, with what the member may do with it.
struct Usable {
    flags: AccessFlags,
    fields: BTreeMap<String, FieldAccess>,
}

impl Usable {
    fn read(&self) -> bool {
        self.flags.read
    }

    fn create(&self) -> bool {
        self.flags.read && self.flags.create
    }

    /// Whether the member may read `field` (an API name).
    fn reads(&self, field: &str) -> bool {
        self.flags.read && self.fields.get(field).is_some_and(|access| access.read)
    }

    /// Whether the member may set `field` (an API name) on a new record.
    fn sets(&self, field: &str) -> bool {
        self.create() && self.fields.get(field).is_some_and(|access| access.edit)
    }
}

/// The objects in service that guided creates name, by API name. An
/// object missing from it is not in service in the workspace.
struct Catalog(BTreeMap<String, Usable>);

impl Catalog {
    fn get(&self, api_name: &str) -> Option<&Usable> {
        self.0.get(api_name)
    }

    fn in_service(&self, api_name: &str) -> bool {
        self.0.contains_key(api_name)
    }

    /// `fields` of `object` the member may set, as API names.
    fn settable(&self, object: &str, fields: &[String]) -> Vec<String> {
        let Some(usable) = self.get(object) else {
            return Vec::new();
        };
        fields
            .iter()
            .map(|field| field_api(object, field))
            .filter(|field| usable.sets(field))
            .collect()
    }
}

/// Every object a guided create names, by API name.
fn named_objects(plugin: &str, declared: &GuidedCreateDecl) -> BTreeSet<String> {
    let mut named = BTreeSet::from([object_api(plugin, &declared.object)]);
    for step in &declared.steps {
        for object in step.objects.iter().chain(step.object.iter()) {
            named.insert(object_api(plugin, object));
        }
        if let Some(relationship) = &step.relationship {
            named.insert(object_api(plugin, &relationship.object));
        }
    }
    for option in &declared.create_options {
        for record in &option.records {
            named.insert(object_api(plugin, &record.object));
        }
    }
    named
}

/// What a step offers to later steps' `sets`: the objects whose record it
/// picks or makes, by API name.
type Offered = BTreeMap<String, Vec<String>>;

struct Resolver<'a> {
    plugin: &'a str,
    manifest: &'a Manifest,
    language: Option<Language>,
    main: String,
    catalog: &'a Catalog,
    declared: &'a GuidedCreateDecl,
}

impl Resolver<'_> {
    /// The text at `key` of this guided create in the member's language.
    fn text(&self, key: &str, text: &str) -> String {
        let path = format!("guided_creates.{}.{key}", self.declared.name);
        self.manifest
            .translated(self.language, &path, text)
            .to_owned()
    }

    fn main(&self) -> Option<&Usable> {
        self.catalog.get(&self.main)
    }

    fn option(&self, option: &CreateOptionDecl) -> Option<ResolvedCreateOption> {
        let mut records = Vec::new();
        for record in &option.records {
            let object = object_api(self.plugin, &record.object);
            let usable = self.catalog.get(&object)?;
            if !usable.create() {
                return None;
            }
            let mut values = BTreeMap::new();
            for (field, value) in &record.values {
                let field = field_api(&object, field);
                // A value the member could not set by hand is never set.
                if !usable.sets(&field) {
                    return None;
                }
                values.insert(field, value.clone());
            }
            records.push(ResolvedCreateRecord {
                name: record.name.clone(),
                fields: self.catalog.settable(&object, &record.fields),
                object,
                values,
            });
        }
        Some(ResolvedCreateOption {
            name: option.name.clone(),
            label: self.text(
                &format!("create_options.{}.label", option.name),
                &option.label,
            ),
            records,
        })
    }

    fn sets(&self, step: &GuidedStepDecl, offered: &Offered) -> Vec<ResolvedSet> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let mut sets = Vec::new();
        for (field, value) in &step.sets {
            let field = field_api(&self.main, field);
            if !main.sets(&field) {
                continue;
            }
            let Some(reference) = parse_reference(value) else {
                continue;
            };
            let Some(objects) = offered.get(reference.source) else {
                continue;
            };
            let mut from_fields = BTreeMap::new();
            if reference.part != "id" {
                // Each object's own field: objects of different plugins
                // name the same field differently.
                for object in objects {
                    let api = field_api(object, reference.part);
                    if self
                        .catalog
                        .get(object)
                        .is_some_and(|usable| usable.reads(&api))
                    {
                        from_fields.insert(object.clone(), api);
                    }
                }
                // A part that names one of the step's objects, or a record
                // one of its create options makes, is that record's id.
                if from_fields.is_empty()
                    && !objects
                        .iter()
                        .any(|object| local_name(object) == reference.part)
                    && !self.makes_record(reference.source, reference.part)
                {
                    continue;
                }
            }
            sets.push(ResolvedSet {
                field,
                step: reference.source.to_owned(),
                part: reference.part.to_owned(),
                from_fields,
            });
        }
        sets
    }

    /// Whether a create option of step `source` makes a record named
    /// `name`.
    fn makes_record(&self, source: &str, name: &str) -> bool {
        self.declared
            .steps
            .iter()
            .filter(|step| step.name == source)
            .flat_map(|step| &step.create_options)
            .filter_map(|option| {
                self.declared
                    .create_options
                    .iter()
                    .find(|declared| &declared.name == option)
            })
            .any(|option| option.records.iter().any(|record| record.name == name))
    }

    fn fallback(&self, step: &GuidedStepDecl) -> Option<ResolvedGuidedStep> {
        let fields = self.catalog.settable(&self.main, &step.fallback_fields);
        (!fields.is_empty()).then(|| ResolvedGuidedStep {
            fields,
            fallback: true,
            ..bare(step, GuidedStepKind::Fields)
        })
    }

    /// One step for the member, and the objects it offers to `sets`; or
    /// `None` when the member is not shown it.
    fn step(
        &self,
        step: &GuidedStepDecl,
        offered: &Offered,
    ) -> Option<(ResolvedGuidedStep, Vec<String>)> {
        let qualify = |name: &String| object_api(self.plugin, name);
        match step.kind {
            GuidedStepKind::PickOrCreate => {
                let named: Vec<String> = step.objects.iter().map(qualify).collect();
                if !named.iter().all(|object| self.catalog.in_service(object)) {
                    return self.fallback(step).map(|step| (step, Vec::new()));
                }
                let objects: Vec<String> = named
                    .into_iter()
                    .filter(|object| self.catalog.get(object).is_some_and(Usable::read))
                    .collect();
                let create_options: Vec<ResolvedCreateOption> = step
                    .create_options
                    .iter()
                    .filter_map(|name| {
                        self.declared
                            .create_options
                            .iter()
                            .find(|option| &option.name == name)
                    })
                    .filter_map(|option| self.option(option))
                    .collect();
                if objects.is_empty() && create_options.is_empty() {
                    return None;
                }
                Some((
                    ResolvedGuidedStep {
                        objects: objects.clone(),
                        create_options,
                        ..bare(step, step.kind)
                    },
                    objects,
                ))
            }
            GuidedStepKind::Place => {
                let object = step.object.as_ref().map(qualify)?;
                let Some(usable) = self.catalog.get(&object) else {
                    return self.fallback(step).map(|step| (step, Vec::new()));
                };
                let address_field = step
                    .address_field
                    .as_ref()
                    .map(|field| field_api(&object, field))?;
                if !usable.reads(&address_field) {
                    return None;
                }
                let can_create = usable.sets(&address_field);
                let relationship = step.relationship.as_ref().and_then(|declared| {
                    let related = qualify(&declared.object);
                    let linking = self.catalog.get(&related)?;
                    if !linking.create() {
                        return None;
                    }
                    Some(ResolvedRelationship {
                        role_field: declared
                            .role_field
                            .as_ref()
                            .map(|field| field_api(&related, field))
                            .filter(|field| linking.sets(field)),
                        primary_field: declared
                            .primary_field
                            .as_ref()
                            .map(|field| field_api(&object, field))
                            .filter(|field| {
                                usable.flags.edit
                                    && usable.fields.get(field).is_some_and(|access| access.edit)
                            }),
                        object: related,
                    })
                });
                Some((
                    ResolvedGuidedStep {
                        object: Some(object.clone()),
                        address_field: Some(address_field),
                        can_create,
                        relationship,
                        ..bare(step, step.kind)
                    },
                    vec![object],
                ))
            }
            GuidedStepKind::Fields => {
                let fields = self.catalog.settable(&self.main, &step.fields);
                (!fields.is_empty()).then(|| {
                    (
                        ResolvedGuidedStep {
                            fields,
                            ..bare(step, step.kind)
                        },
                        Vec::new(),
                    )
                })
            }
            GuidedStepKind::OptionalRecord => {
                let object = step.object.as_ref().map(qualify)?;
                let Some(usable) = self.catalog.get(&object) else {
                    return self.fallback(step).map(|step| (step, Vec::new()));
                };
                if !usable.create() {
                    return None;
                }
                // A record made after the one being made, pointing at it:
                // only when the member may set that link themselves. It
                // offers nothing to `sets`, being made last.
                let main_field = match &step.main_field {
                    Some(field) => {
                        let field = field_api(&object, field);
                        if !usable.sets(&field) {
                            return None;
                        }
                        Some(field)
                    }
                    None => None,
                };
                let offers = if main_field.is_some() {
                    Vec::new()
                } else {
                    vec![object.clone()]
                };
                Some((
                    ResolvedGuidedStep {
                        fields: self.catalog.settable(&object, &step.fields),
                        object: Some(object),
                        main_field,
                        ..bare(step, step.kind)
                    },
                    offers,
                ))
            }
            GuidedStepKind::Review => Some((bare(step, step.kind), Vec::new())),
        }
        .map(|(mut resolved, objects)| {
            if !resolved.fallback {
                resolved.sets = self.sets(step, &with(offered, &step.name, &objects));
            }
            (resolved, objects)
        })
    }

    fn resolve(&self) -> Option<ResolvedGuidedCreate> {
        let main = self.main()?;
        if !main.create() {
            return None;
        }
        let mut offered = Offered::new();
        let mut steps = Vec::new();
        for step in &self.declared.steps {
            let Some((resolved, objects)) = self.step(step, &offered) else {
                continue;
            };
            if !objects.is_empty() {
                offered.insert(step.name.clone(), objects);
            }
            steps.push(ResolvedGuidedStep {
                title: self.text(&format!("steps.{}.title", step.name), &step.title),
                ..resolved
            });
        }
        if steps.iter().all(|step| step.kind == "review") {
            return None;
        }
        Some(ResolvedGuidedCreate {
            id: format!("{}:{}", self.plugin, self.declared.name),
            plugin: self.plugin.to_owned(),
            label: self.text("label", &self.declared.label),
            object: self.main.clone(),
            steps,
        })
    }
}

/// `offered` with `step` offering `objects`, for a step's own `sets`.
fn with(offered: &Offered, step: &str, objects: &[String]) -> Offered {
    let mut offered = offered.clone();
    if !objects.is_empty() {
        offered.insert(step.to_owned(), objects.to_vec());
    }
    offered
}

fn bare(step: &GuidedStepDecl, kind: GuidedStepKind) -> ResolvedGuidedStep {
    ResolvedGuidedStep {
        name: step.name.clone(),
        kind: kind.as_str(),
        title: step.title.clone(),
        objects: Vec::new(),
        object: None,
        address_field: None,
        can_create: false,
        relationship: None,
        fields: Vec::new(),
        create_options: Vec::new(),
        sets: Vec::new(),
        main_field: None,
        fallback: false,
    }
}

impl ObjectService {
    /// The guided creates `plugins` declare, resolved for the caller: only
    /// for objects they may create, with only the steps, fields and create
    /// options they may use.
    pub async fn resolve_guided_creates(
        &self,
        plugins: &[&Manifest],
    ) -> Result<Vec<ResolvedGuidedCreate>, ObjectError> {
        if plugins
            .iter()
            .all(|manifest| manifest.guided_creates.is_empty())
        {
            return Ok(Vec::new());
        }
        let mut named = BTreeSet::new();
        for manifest in plugins {
            for declared in &manifest.guided_creates {
                named.extend(named_objects(&manifest.id, declared));
            }
        }
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let in_service: BTreeSet<String> = tx
            .list_objects()
            .await?
            .into_iter()
            .filter(|object| object.owner_plugin.as_deref() == Some(owner_of(&object.api_name)))
            .map(|object| object.api_name)
            .collect();
        let mut catalog = BTreeMap::new();
        for api_name in named.intersection(&in_service) {
            // The listing leaves fields out; each object is read whole.
            let Some(object) = tx.object_by_api_name(api_name).await? else {
                continue;
            };
            let usable = self.usable(tx.as_mut(), &access, &object).await?;
            catalog.insert(object.api_name, usable);
        }
        tx.commit().await?;
        let catalog = Catalog(catalog);
        Ok(plugins
            .iter()
            .flat_map(|manifest| {
                let catalog = &catalog;
                manifest.guided_creates.iter().filter_map(move |declared| {
                    Resolver {
                        plugin: &manifest.id,
                        manifest,
                        language: self.language(),
                        main: object_api(&manifest.id, &declared.object),
                        catalog,
                        declared,
                    }
                    .resolve()
                })
            })
            .collect())
    }

    async fn usable(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
    ) -> Result<Usable, ObjectError> {
        let flags = access.for_object(object.id);
        if !flags.read {
            return Ok(Usable {
                flags,
                fields: BTreeMap::new(),
            });
        }
        let hidden = self.hidden_fields(tx, access, object).await?;
        let mut fields: BTreeMap<String, FieldAccess> = object
            .fields
            .iter()
            .filter(|field| field.is_active())
            .map(|field| {
                let found = if hidden.contains(&field.api_name) {
                    FieldAccess {
                        read: false,
                        edit: false,
                    }
                } else {
                    access.field(field)
                };
                (field.api_name.clone(), found)
            })
            .collect();
        // The record's name is part of every record the member may make.
        fields.insert(
            "name".into(),
            FieldAccess {
                read: true,
                edit: flags.create || flags.edit,
            },
        );
        Ok(Usable { flags, fields })
    }

    /// The objects and fields of dependencies that `manifest`'s guided
    /// creates name and the caller's workspace does not have. Only a plugin
    /// installer for `manifest.id` may ask; the plugin's own objects and
    /// fields are checked by the contract when the manifest is read.
    pub async fn check_plugin_guided_creates(
        &self,
        manifest: &Manifest,
    ) -> Result<Vec<PluginGuidedCreateIssue>, ObjectError> {
        if self.caller().installer() != Some(manifest.id.as_str()) {
            return Err(ObjectError::PermissionDenied);
        }
        let mut issues = Vec::new();
        if manifest.guided_creates.is_empty() {
            return Ok(issues);
        }
        let plugin = manifest.id.as_str();
        let mut tx = self.begin().await?;
        let mut objects: BTreeMap<String, Option<ObjectDefinition>> = BTreeMap::new();
        for declared in &manifest.guided_creates {
            for object in named_objects(plugin, declared) {
                if owner_of(&object) == plugin || objects.contains_key(&object) {
                    continue;
                }
                let found = tx
                    .object_by_api_name(&object)
                    .await?
                    .filter(|found| found.owner_plugin.as_deref() == Some(owner_of(&object)));
                objects.insert(object, found);
            }
            let mut unresolved = BTreeSet::new();
            for (object, field) in dependency_fields(plugin, declared) {
                match objects.get(&object) {
                    Some(None) => {
                        unresolved.insert(object);
                    }
                    Some(Some(found)) if found.field(&field_api(&object, &field)).is_none() => {
                        unresolved.insert(format!("{object}.{}", field_api(&object, &field)));
                    }
                    _ => {}
                }
            }
            for object in named_objects(plugin, declared) {
                if matches!(objects.get(&object), Some(None)) {
                    unresolved.insert(object);
                }
            }
            // A field of what a step picks or makes, used in `sets`, need
            // only be declared by one of the step's objects.
            for step in &declared.steps {
                for value in step.sets.values() {
                    let Some(reference) = parse_reference(value).filter(|found| found.part != "id")
                    else {
                        continue;
                    };
                    let Some(source) = declared
                        .steps
                        .iter()
                        .find(|step| step.name == reference.source)
                    else {
                        continue;
                    };
                    let named: Vec<String> = source
                        .objects
                        .iter()
                        .chain(source.object.iter())
                        .map(|object| object_api(plugin, object))
                        .collect();
                    // The plugin's own objects are checked by the contract.
                    if named.iter().any(|object| owner_of(object) == plugin) {
                        continue;
                    }
                    let declares = |object: &String| {
                        objects.get(object).is_some_and(|found| {
                            found.as_ref().is_some_and(|found| {
                                reference.part == "name"
                                    || found.field(&field_api(object, reference.part)).is_some()
                            })
                        })
                    };
                    let present: Vec<&String> = named
                        .iter()
                        .filter(|object| matches!(objects.get(*object), Some(Some(_))))
                        .collect();
                    if let Some(first) = present.first() {
                        if !named.iter().any(declares) {
                            unresolved
                                .insert(format!("{first}.{}", field_api(first, reference.part)));
                        }
                    }
                }
            }
            issues.extend(unresolved.into_iter().map(|item| PluginGuidedCreateIssue {
                guided_create: declared.name.clone(),
                item,
                code: PLUGIN_GUIDED_CREATE_UNRESOLVED,
            }));
        }
        tx.commit().await?;
        Ok(issues)
    }
}

/// The fields a guided create names on objects other than its plugin's
/// own, as (object API name, field as declared). The record's name is not
/// a field and is left out.
fn dependency_fields(plugin: &str, declared: &GuidedCreateDecl) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut add = |object: &str, field: &str| {
        let object = object_api(plugin, object);
        if owner_of(&object) != plugin && field != "name" {
            fields.push((object, field.to_owned()));
        }
    };
    for step in &declared.steps {
        if let Some(object) = &step.object {
            for field in step.fields.iter().chain(step.address_field.iter()) {
                add(object, field);
            }
            if let Some(relationship) = &step.relationship {
                if let Some(field) = &relationship.primary_field {
                    add(object, field);
                }
            }
        }
        if let Some(relationship) = &step.relationship {
            if let Some(field) = &relationship.role_field {
                add(&relationship.object, field);
            }
        }
    }
    for option in &declared.create_options {
        for record in &option.records {
            for field in record.fields.iter().chain(record.values.keys()) {
                add(&record.object, field);
            }
        }
    }
    fields
}
