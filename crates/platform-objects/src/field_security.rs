//! Field-level permissions (G5 of ADR 0035, #316).
//!
//! A field may name a `read_permission` and a `write_permission`, both
//! permission ids from the kernel RBAC catalog. A member without the read
//! permission never sees the field: not in records, queries, search,
//! history, the change feed, related lists, timelines or replicas, and a
//! query or write that names it is answered exactly as if the field did not
//! exist (ADR 0019 §3). A member who reads a field but lacks its write
//! permission has their changes to it refused with
//! [`FIELD_NOT_WRITABLE`]. Writing a field always needs reading it.
//!
//! Formula fields and roll-up summaries are evaluated with full access and
//! hidden whenever they depend on a field the member cannot read, so a
//! derived value never leaks a hidden one.
//!
//! [`FieldSecurity::field`] is the one place a field's access is decided.
//! Role-based field-level security (#316) extends it with per-role grants
//! without changing any caller.
//!
//! System context bypasses the check, as it bypasses sharing (ADR 0016,
//! ADR 0022 §3): the kernel, a plugin's installation, the migrator (G4,
//! once it lands, through the same system paths), automations, validation
//! rules, lookup filters and roll-up summaries kept current read and write
//! every field. Their authors are held to their own access instead: an
//! automation, a validation rule or a lookup filter a member writes may
//! name only the fields that member reads, and an automation may set only
//! fields they may change (`ObjectService::authored_objects`). Member
//! permissions never bypass it: `records.view_all` and
//! `records.modify_all` widen record access, not field access.

use crate::formula::{FieldRef, Leaf, Node};
use crate::service::ObjectService;
use crate::{
    FieldDefinition, FieldType, ObjectAccess, ObjectCaller, ObjectDefinition, ObjectError,
    ObjectTx, Record, ValidationIssue,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// A write changes a field the member may read but not change.
pub const FIELD_NOT_WRITABLE: &str = "records.field_not_writable";
/// A field permission is not a permission id, or not one the field takes.
pub const FIELD_PERMISSION_INVALID: &str = "objects.field_permission_invalid";
/// A field permission names no permission in the workspace's catalog.
pub const FIELD_PERMISSION_UNKNOWN: &str = "objects.field_permission_unknown";
/// Longest permission id a field may name.
pub const PERMISSION_ID_MAX: usize = 120;

/// What a caller may do with one field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FieldAccess {
    pub read: bool,
    pub edit: bool,
}

impl FieldAccess {
    pub const FULL: Self = Self {
        read: true,
        edit: true,
    };
}

/// Decides what a caller may do with each field. It is resolved with the
/// caller's object access ([`ObjectAccess`]), so every engine path that
/// reads or writes as the caller applies it.
#[derive(Debug, Clone)]
pub struct FieldSecurity {
    /// The caller's system permissions; `None` in system context, where
    /// every field is readable and writable.
    permissions: Option<BTreeSet<String>>,
}

impl Default for FieldSecurity {
    /// Holds no permissions: a field that names one is hidden.
    fn default() -> Self {
        Self {
            permissions: Some(BTreeSet::new()),
        }
    }
}

impl FieldSecurity {
    /// System context: every field.
    pub fn system() -> Self {
        Self { permissions: None }
    }

    /// The member's field access. A plugin installer works on definitions
    /// only and is system context.
    pub fn for_caller(caller: &ObjectCaller) -> Self {
        if caller.installer().is_some() {
            return Self::system();
        }
        Self {
            permissions: Some(caller.permissions().clone()),
        }
    }

    pub fn is_system(&self) -> bool {
        self.permissions.is_none()
    }

    /// The one check: whether the caller may read and change `field`.
    /// Role-based field-level security (#316) adds its grants here.
    pub fn field(&self, field: &FieldDefinition) -> FieldAccess {
        let Some(held) = &self.permissions else {
            // A read-only field is changed by nobody, the platform included
            // (ADR 0035 slice 3); only an import sets its values.
            return FieldAccess {
                read: true,
                edit: !field.read_only,
            };
        };
        let holds = |permission: &Option<String>| {
            permission
                .as_deref()
                .is_none_or(|permission| held.contains(permission))
        };
        let read = holds(&field.read_permission);
        FieldAccess {
            read,
            edit: read && !field.read_only && holds(&field.write_permission),
        }
    }
}

/// Checks a permission id a field names: lowercase dotted segments such as
/// `contacts.people.custom-fields.read`. Blank clears it.
pub fn permission_id(
    key: &'static str,
    value: Option<&str>,
) -> Result<Option<String>, ValidationIssue> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let segment = |segment: &str| {
        !segment.is_empty()
            && segment.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
            })
    };
    let mut segments = value.split('.');
    let starts_with_letter = value.as_bytes()[0].is_ascii_lowercase();
    let valid = value.len() <= PERMISSION_ID_MAX
        && starts_with_letter
        && value.contains('.')
        && segments.all(segment);
    if valid {
        Ok(Some(value.to_owned()))
    } else {
        Err(ValidationIssue::new(
            key,
            FIELD_PERMISSION_INVALID,
            format!(
                "use a permission id of up to {PERMISSION_ID_MAX} characters, such as objects.manage"
            ),
        ))
    }
}

/// Checks the permissions a field is given against its type: formula and
/// roll-up summary values are computed, never written, so they take a read
/// permission only.
pub(crate) fn check_permissions(field: &FieldDefinition) -> Result<(), ValidationIssue> {
    if field.write_permission.is_some()
        && matches!(field.field_type, FieldType::Formula | FieldType::Rollup)
    {
        return Err(ValidationIssue::new(
            "write_permission",
            FIELD_PERMISSION_INVALID,
            "formula and roll-up summary fields are never written; give them a read permission only",
        ));
    }
    Ok(())
}

/// Whether a read of `object` may need fields hidden: some field names a
/// read permission, or a formula or roll-up summary may depend on one
/// elsewhere.
pub(crate) fn may_hide(object: &ObjectDefinition) -> bool {
    object.fields.iter().any(|field| {
        field.is_active()
            && (field.read_permission.is_some()
                || matches!(field.field_type, FieldType::Formula | FieldType::Rollup))
    })
}

/// `object` without the `hidden` fields, so that everything resolved against
/// it treats them as missing.
pub(crate) fn visible(object: &ObjectDefinition, hidden: &BTreeSet<String>) -> ObjectDefinition {
    if hidden.is_empty() {
        return object.clone();
    }
    let mut visible = object.clone();
    visible
        .fields
        .retain(|field| !hidden.contains(&field.api_name));
    // A member who cannot read the path field sees no path or board by it.
    if visible
        .path_field
        .as_ref()
        .is_some_and(|field| hidden.contains(field))
    {
        visible.path_field = None;
    }
    (visible.calendar_start, visible.calendar_end) = visible_calendar(
        object.calendar_start.as_deref(),
        object.calendar_end.as_deref(),
        hidden,
    );
    visible
}

/// The calendar fields a member sees (ADR 0041 §4): none without the start,
/// and the start alone without the end, so Reschedule never moves a field
/// the member cannot read.
fn visible_calendar(
    start: Option<&str>,
    end: Option<&str>,
    hidden: &BTreeSet<String>,
) -> (Option<String>, Option<String>) {
    match start {
        Some(start) if !hidden.contains(start) => (
            Some(start.to_owned()),
            end.filter(|end| !hidden.contains(*end)).map(str::to_owned),
        ),
        _ => (None, None),
    }
}

/// Removes the values of hidden fields from a record.
pub(crate) fn strip(record: &mut Record, hidden: &BTreeSet<String>) {
    if !hidden.is_empty() {
        record.values.retain(|key, _| !hidden.contains(key));
    }
}

/// Every field reference in a compiled formula.
fn references<'a>(node: &'a Node, out: &mut Vec<&'a FieldRef>) {
    match node {
        Node::Const(_) => {}
        Node::Field(field) | Node::Prior(field) | Node::Changed(field) => out.push(field),
        Node::Unary(_, operand) => references(operand, out),
        Node::Binary(_, left, right) => {
            references(left, out);
            references(right, out);
        }
        Node::Call(_, arguments) => arguments
            .iter()
            .for_each(|argument| references(argument, out)),
        Node::Matches(subject, _) => references(subject, out),
        // Only validation rules count related records.
        Node::Related(_) => {}
    }
}

/// Whether a roll-up summary reads a field the caller cannot: the details'
/// relationship field or the field it summarises.
async fn rollup_hidden(
    tx: &mut dyn ObjectTx,
    access: &ObjectAccess,
    field: &FieldDefinition,
    details: &mut BTreeMap<String, Option<ObjectDefinition>>,
) -> Result<bool, ObjectError> {
    let Some(rollup) = &field.rollup else {
        return Ok(false);
    };
    if !details.contains_key(&rollup.object) {
        let loaded = tx.object_by_api_name(&rollup.object).await?;
        details.insert(rollup.object.clone(), loaded);
    }
    let Some(Some(detail)) = details.get(&rollup.object) else {
        return Ok(false);
    };
    Ok(detail
        .fields
        .iter()
        .filter(|candidate| {
            candidate.id == rollup.relationship_id || Some(candidate.id) == rollup.field_id
        })
        .any(|candidate| !access.field(candidate).read))
}

impl ObjectService {
    /// Whether the formulas the caller writes are held to the fields the
    /// caller reads: a member who customises an object without
    /// `objects.manage` (G10). Administrators set field permissions
    /// themselves, so holding them would protect nothing; a plugin's
    /// installation and the migrator are system context.
    pub(crate) fn authoring_held(&self) -> bool {
        let caller = self.caller();
        !(FieldSecurity::for_caller(caller).is_system()
            || caller.is_migrator()
            || caller.can_manage())
    }

    /// The objects a formula the caller writes may read: `objects` with the
    /// fields the caller cannot read removed from each, so an automation,
    /// a validation rule, a lookup filter or a formula field that names one
    /// is refused as if the field did not exist. Automations, rules and
    /// lookup filters run with every field (system context), and formula
    /// fields are inlined into them, so without this a member could have
    /// one copy a hidden value into a field they read, or test it through a
    /// rule's outcome. Unchanged for callers [`Self::authoring_held`]
    /// leaves out.
    pub(crate) async fn authored_objects(
        &self,
        tx: &mut dyn ObjectTx,
        objects: BTreeMap<Uuid, ObjectDefinition>,
    ) -> Result<BTreeMap<Uuid, ObjectDefinition>, ObjectError> {
        if !self.authoring_held() {
            return Ok(objects);
        }
        let access = self.access(tx).await?;
        let mut visible_objects = BTreeMap::new();
        for (id, object) in &objects {
            let hidden = self.hidden_fields(tx, &access, object).await?;
            visible_objects.insert(*id, visible(object, &hidden));
        }
        Ok(visible_objects)
    }

    /// One object as [`Self::authored_objects`] leaves it.
    pub(crate) async fn authored_object(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
    ) -> Result<ObjectDefinition, ObjectError> {
        let mut objects = self
            .authored_objects(tx, BTreeMap::from([(object.id, object.clone())]))
            .await?;
        objects.remove(&object.id).ok_or(ObjectError::Invariant)
    }

    /// An object an automation of the caller's writes to: as
    /// [`Self::authored_object`] leaves it, without the fields the caller
    /// reads but may not change either, since the automation writes as the
    /// system. Read-only fields stay, for the engine's own refusal.
    pub(crate) async fn authored_target(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
    ) -> Result<ObjectDefinition, ObjectError> {
        let mut target = self.authored_object(tx, object).await?;
        let fields = FieldSecurity::for_caller(self.caller());
        if self.authoring_held() {
            target
                .fields
                .retain(|field| field.read_only || fields.field(field).edit);
        }
        Ok(target)
    }

    /// The API names of `object`'s fields the caller may not read: those
    /// whose read permission they lack, formula fields that read such a
    /// field (on the record, through a lookup, or through another formula
    /// field), and roll-up summaries of one. Empty in system context.
    pub(crate) async fn hidden_fields(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
    ) -> Result<BTreeSet<String>, ObjectError> {
        if access.fields().is_system() || !may_hide(object) {
            return Ok(BTreeSet::new());
        }
        let mut hidden: BTreeSet<String> = object
            .fields
            .iter()
            .filter(|field| field.is_active() && !access.field(field).read)
            .map(|field| field.api_name.clone())
            .collect();
        let mut details = BTreeMap::new();
        let rollups: Vec<&FieldDefinition> = object
            .fields
            .iter()
            .filter(|field| {
                field.is_active()
                    && field.field_type == FieldType::Rollup
                    && !hidden.contains(&field.api_name)
            })
            .collect();
        for field in rollups {
            if rollup_hidden(tx, access, field, &mut details).await? {
                hidden.insert(field.api_name.clone());
            }
        }
        let formulas: Vec<&FieldDefinition> = object
            .fields
            .iter()
            .filter(|field| {
                field.is_active()
                    && field.field_type == FieldType::Formula
                    && !hidden.contains(&field.api_name)
            })
            .collect();
        if formulas.is_empty() {
            return Ok(hidden);
        }
        let objects = crate::rules::formula_objects(tx, object).await?;
        let by_id: BTreeMap<Uuid, &FieldDefinition> = objects
            .values()
            .flat_map(|candidate| candidate.fields.iter())
            .map(|field| (field.id, field))
            .collect();
        let mut found = Vec::new();
        for field in formulas {
            let (Some(text), Some(kind)) = (&field.formula, field.formula_type) else {
                continue;
            };
            // A formula that no longer compiles has no value to leak.
            let Ok(formula) =
                crate::formula_fields::compile_field(text, kind, object, &objects, Some(field.id))
            else {
                continue;
            };
            let mut reads_hidden = formula
                .uses
                .iter()
                .filter_map(|id| by_id.get(id))
                .any(|used| !access.field(used).read);
            let mut refs = Vec::new();
            references(&formula.node, &mut refs);
            'refs: for reference in refs {
                if reads_hidden {
                    break;
                }
                let mut current = object;
                for hop in &reference.hops {
                    let Some(lookup) = current.field(hop) else {
                        continue 'refs;
                    };
                    if !access.field(lookup).read
                        || (current.id == object.id && hidden.contains(hop))
                    {
                        reads_hidden = true;
                        continue 'refs;
                    }
                    let Some(next) = lookup
                        .reference_object_id
                        .and_then(|target| objects.get(&target))
                    else {
                        continue 'refs;
                    };
                    current = next;
                }
                let Leaf::Field { api_name, .. } = &reference.leaf else {
                    continue;
                };
                let Some(leaf) = current.field(api_name) else {
                    continue;
                };
                reads_hidden = if current.id == object.id {
                    hidden.contains(api_name)
                } else {
                    !access.field(leaf).read
                        || rollup_hidden(tx, access, leaf, &mut details).await?
                };
            }
            if reads_hidden {
                found.push(field.api_name.clone());
            }
        }
        hidden.extend(found);
        Ok(hidden)
    }

    /// Whether `formula`, compiled against `base`, reads a field the caller
    /// may not read: on the record, on a record its lookups lead to, or
    /// through a formula field it uses. A lookup or object it names that is
    /// not in `objects` counts as hidden, so an unknown never passes.
    /// `hidden` caches each object's hidden fields between calls.
    pub(crate) async fn formula_reads_hidden(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        base: &ObjectDefinition,
        objects: &BTreeMap<Uuid, ObjectDefinition>,
        formula: &crate::formula::Formula,
        hidden: &mut BTreeMap<Uuid, BTreeSet<String>>,
    ) -> Result<bool, ObjectError> {
        let mut refs = Vec::new();
        references(&formula.node, &mut refs);
        for reference in refs {
            let mut current = base;
            for hop in &reference.hops {
                let Some(lookup) = current.field(hop) else {
                    return Ok(true);
                };
                if self.hides(tx, access, current, hop, hidden).await? {
                    return Ok(true);
                }
                let Some(next) = lookup
                    .reference_object_id
                    .and_then(|target| objects.get(&target))
                else {
                    return Ok(true);
                };
                current = next;
            }
            if let Leaf::Field { api_name, .. } = &reference.leaf {
                if self.hides(tx, access, current, api_name, hidden).await? {
                    return Ok(true);
                }
            }
        }
        for used in &formula.uses {
            let owner = objects
                .values()
                .find(|object| object.fields.iter().any(|field| field.id == *used));
            let Some((owner, field)) = owner.and_then(|owner| {
                owner
                    .fields
                    .iter()
                    .find(|field| field.id == *used)
                    .map(|field| (owner, field.api_name.clone()))
            }) else {
                return Ok(true);
            };
            if self.hides(tx, access, owner, &field, hidden).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether `field` of `object` is hidden from the caller, through the
    /// cache of [`ObjectService::formula_reads_hidden`].
    pub(crate) async fn hides(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        object: &ObjectDefinition,
        field: &str,
        hidden: &mut BTreeMap<Uuid, BTreeSet<String>>,
    ) -> Result<bool, ObjectError> {
        let fields = match hidden.entry(object.id) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(self.hidden_fields(tx, access, object).await?)
            }
        };
        Ok(fields.contains(field))
    }

    /// Refuses a write naming a field the caller cannot read exactly as one
    /// naming a field the object does not have, before any value is looked
    /// at, so a refusal never tells a hidden value apart.
    pub(crate) fn check_readable_input(
        access: &ObjectAccess,
        object: &ObjectDefinition,
        body: &Map<String, Value>,
    ) -> Result<(), ObjectError> {
        let issues: Vec<ValidationIssue> = body
            .keys()
            .filter(|key| {
                object
                    .field(key)
                    .is_some_and(|field| !access.field(field).read)
            })
            .map(|key| {
                ValidationIssue::new(
                    key.clone(),
                    "records.field_unknown",
                    "this object has no such field",
                )
            })
            .collect();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(ObjectError::Validation(issues))
        }
    }

    /// Refuses a write in system context (an automation) that sets or
    /// changes a read-only field (ADR 0035 slice 3), as
    /// [`ObjectService::check_writable_input`] refuses a member's.
    pub(crate) fn check_read_only_input(
        object: &ObjectDefinition,
        body: &Map<String, Value>,
        changed: &[String],
        creating: bool,
    ) -> Result<(), ObjectError> {
        let issues: Vec<ValidationIssue> = body
            .keys()
            .filter(|key| creating || changed.contains(key))
            .filter(|key| object.field(key).is_some_and(|field| field.read_only))
            .map(|key| {
                ValidationIssue::new(key.clone(), FIELD_NOT_WRITABLE, "this field is read-only")
            })
            .collect();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(ObjectError::Refused(FIELD_NOT_WRITABLE, issues))
        }
    }

    /// Refuses a write that sets a field the caller reads but may not
    /// change: on a create, any value given for one (its default still
    /// applies), on an update, a value that differs from the stored one.
    pub(crate) fn check_writable_input(
        access: &ObjectAccess,
        object: &ObjectDefinition,
        body: &Map<String, Value>,
        changed: &[String],
        creating: bool,
    ) -> Result<(), ObjectError> {
        let issues: Vec<ValidationIssue> = body
            .keys()
            .filter(|key| creating || changed.contains(key))
            .filter(|key| {
                object
                    .field(key)
                    .is_some_and(|field| !access.field(field).edit)
            })
            .map(|key| {
                ValidationIssue::new(
                    key.clone(),
                    FIELD_NOT_WRITABLE,
                    "you may read this field but not change it",
                )
            })
            .collect();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(ObjectError::Refused(FIELD_NOT_WRITABLE, issues))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_sees_no_calendar_without_its_start() {
        let hidden = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        let (start, end) = (Some("custom:starts"), Some("custom:ends"));
        assert_eq!(
            visible_calendar(start, end, &hidden(&[])),
            (Some("custom:starts".into()), Some("custom:ends".into()))
        );
        assert_eq!(
            visible_calendar(start, end, &hidden(&["custom:ends"])),
            (Some("custom:starts".into()), None)
        );
        assert_eq!(
            visible_calendar(start, end, &hidden(&["custom:starts"])),
            (None, None)
        );
        assert_eq!(visible_calendar(None, None, &hidden(&[])), (None, None));
    }

    #[test]
    fn permission_ids_are_dotted_lowercase_names() {
        assert_eq!(
            permission_id(
                "read_permission",
                Some(" contacts.people.custom-fields.read ")
            ),
            Ok(Some("contacts.people.custom-fields.read".into()))
        );
        assert_eq!(permission_id("read_permission", Some("  ")), Ok(None));
        assert_eq!(permission_id("read_permission", None), Ok(None));
        for invalid in [
            "objects",
            "Objects.manage",
            "1objects.manage",
            "objects..manage",
            "objects.manage.",
            "objects manage.x",
            &format!("a.{}", "b".repeat(PERMISSION_ID_MAX)),
        ] {
            assert!(
                permission_id("read_permission", Some(invalid)).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn writing_needs_reading_and_system_context_reads_everything() {
        let now = chrono::Utc::now();
        let mut field = FieldDefinition {
            id: Uuid::nil(),
            object_id: Uuid::nil(),
            api_name: "custom:salary".into(),
            label: "Salary".into(),
            description: None,
            field_type: FieldType::Number,
            origin: crate::Origin::Workspace,
            required: false,
            unique: false,
            indexed: false,
            searchable: false,
            track_history: false,
            max_length: None,
            scale: None,
            options: Vec::new(),
            default_value: None,
            reference_object_id: None,
            reference_object: None,
            reference_object_ids: Vec::new(),
            reference_objects: Vec::new(),
            delete_behaviour: None,
            hierarchy: false,
            shown_for: None,
            extensible: false,
            lookup_filter: None,
            formula: None,
            formula_type: None,
            rollup: None,
            read_permission: None,
            write_permission: None,
            governance: Default::default(),
            read_only: false,
            position: 0,
            status: crate::DefinitionStatus::Active,
            version: 1,
            created_at: now,
            created_by: None,
            updated_at: now,
            updated_by: None,
            plugin_settings: None,
        };
        field.read_permission = Some("hr.salary.read".into());
        field.write_permission = Some("hr.salary.write".into());
        let with = |permissions: &[&str]| FieldSecurity {
            permissions: Some(permissions.iter().map(|p| (*p).to_owned()).collect()),
        };
        assert_eq!(
            with(&[]).field(&field),
            FieldAccess {
                read: false,
                edit: false
            }
        );
        assert_eq!(
            with(&["hr.salary.write"]).field(&field),
            FieldAccess {
                read: false,
                edit: false
            },
            "a write permission alone gives nothing"
        );
        assert_eq!(
            with(&["hr.salary.read"]).field(&field),
            FieldAccess {
                read: true,
                edit: false
            }
        );
        assert_eq!(
            with(&["hr.salary.read", "hr.salary.write"]).field(&field),
            FieldAccess::FULL
        );
        assert_eq!(FieldSecurity::system().field(&field), FieldAccess::FULL);
        assert!(
            !FieldSecurity::default().field(&field).read,
            "the default holds no permissions"
        );
        field.read_permission = None;
        field.write_permission = None;
        assert_eq!(FieldSecurity::default().field(&field), FieldAccess::FULL);
    }
}
