//! Quick actions (ADR 0032): administrator-defined shortcuts on an object's
//! record page that update a few chosen fields or create a related child
//! record, with constant presets.
//!
//! An action is metadata like a validation rule (ADR 0021). It grants
//! nothing: running it goes through the normal create and update APIs with
//! the member's own permissions. Presets are checked against their field's
//! type when the action is saved, with the same value validation as record
//! writes. Deleting a field, a child object's reference field or an object
//! updates or deletes the actions that depend on it in the same transaction.
//!
//! An update action may be offered only while one of the object's
//! picklists holds some values ([`OfferedWhen`]), such as a case's Close
//! from the statuses before it. Running one through
//! [`ObjectService::run_quick_action`] checks that against the record the
//! member read, then saves the action's fields and presets through the
//! normal update, as the member.
//!
//! A plugin may declare update actions on its objects
//! (`[[objects.quick_actions]]`, ADR 0041 §7). The installer keeps them in
//! line with the manifest ([`ObjectService::put_plugin_quick_actions`]);
//! administrators cannot change or delete them (`objects.plugin_owned`).

use crate::events::Change;
use crate::service::{MutationContext, ObjectService};
use crate::values;
use crate::{
    CreateQuickAction, FieldDefinition, FieldType, MutationSource, ObjectAccess, ObjectDefinition,
    ObjectError, ObjectTx, OfferedWhen, QuickAction, QuickActionKind, Record, RunQuickAction,
    UpdateQuickAction, ValidationIssue,
};
use chrono::Utc;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Quick actions per object.
pub const QUICK_ACTIONS_PER_OBJECT_MAX: usize = 10;
/// Fields one action's form may ask for.
pub const QUICK_ACTION_FIELDS_MAX: usize = 20;
/// Presets one action may apply.
pub const QUICK_ACTION_PRESETS_MAX: usize = 20;
const LABEL_MAX: usize = 80;
/// Values an action's `offered_when` may name.
pub const OFFERED_WHEN_VALUES_MAX: usize = 50;
/// The record no longer holds a value the action is offered from: it
/// changed since it was read, or the action does not apply to it.
pub const QUICK_ACTION_NOT_OFFERED: &str = "quick_actions.not_offered";

fn issue(
    field: impl Into<String>,
    code: &'static str,
    detail: impl Into<String>,
) -> ValidationIssue {
    ValidationIssue::new(field, code, detail)
}

/// Why `api_name` cannot be used in an action's form or presets, if it
/// cannot. The record name is addressed as `name`, as in the record API.
fn field_problem(
    form: &ObjectDefinition,
    target_field: Option<&str>,
    api_name: &str,
) -> Option<(&'static str, String)> {
    if api_name == "name" {
        return None;
    }
    let Some(field) = form.field(api_name) else {
        return Some((
            "quick_actions.field_unknown",
            format!("{} has no field {api_name}", form.api_name),
        ));
    };
    if matches!(field.field_type, FieldType::Formula | FieldType::Rollup) {
        return Some((
            "quick_actions.field_not_allowed",
            "formula and roll-up summary fields are computed and cannot be chosen or preset".into(),
        ));
    }
    if field.field_type.holds_files() {
        return Some((
            "quick_actions.field_not_allowed",
            "a photo or a signature is saved at once, not with a form".into(),
        ));
    }
    if target_field == Some(api_name) {
        return Some((
            "quick_actions.field_not_allowed",
            "the reference field is set to the current record".into(),
        ));
    }
    None
}

/// Whether a create action on `object_id` may set `field` to its current
/// record: a lookup or master-detail field to it, or a related-to field
/// whose allowlist names it (ADR 0033 §1).
fn points_to(field: &FieldDefinition, object_id: Uuid) -> bool {
    match field.field_type {
        FieldType::RelatedTo => field.reference_object_ids.contains(&object_id),
        kind => kind.is_reference() && field.reference_object_id == Some(object_id),
    }
}

/// Checks an action against the object it belongs to and, for a create
/// action, the child object its form writes to. Presets are normalised in
/// place, as record values are.
pub(crate) fn check_action(
    action: &mut QuickAction,
    object: &ObjectDefinition,
    target: Option<&ObjectDefinition>,
    country: Option<&str>,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    if !crate::rules::valid_name(&action.name) {
        issues.push(issue(
            "name",
            "quick_actions.name_invalid",
            "use a lowercase letter, then lowercase letters, digits or underscores, up to 63",
        ));
    }
    let length = action.label.chars().count();
    if length == 0 || length > LABEL_MAX || action.label.chars().any(char::is_control) {
        issues.push(issue(
            "label",
            "quick_actions.label_invalid",
            format!("enter between 1 and {LABEL_MAX} printable characters"),
        ));
    }
    if action.position < 0 {
        issues.push(issue(
            "position",
            "quick_actions.position_invalid",
            "use a position of 0 or more",
        ));
    }
    let form = match action.kind {
        QuickActionKind::Update => Some(object),
        QuickActionKind::Create => target,
    };
    if let (QuickActionKind::Create, Some(target), Some(target_field)) =
        (action.kind, target, action.target_field.as_deref())
    {
        let points_here = target
            .field(target_field)
            .is_some_and(|field| points_to(field, object.id));
        if !points_here {
            issues.push(issue(
                "target_field",
                "quick_actions.target_field_invalid",
                format!(
                    "use a lookup or master-detail field on {} that points to {}, or a related-to field that allows it",
                    target.api_name, object.api_name
                ),
            ));
        }
    }
    // An update action may ask for nothing and only apply its presets, as
    // a one-press action does; anything else asks for at least one field.
    let presets_only = action.kind == QuickActionKind::Update && !action.presets.is_empty();
    if (action.fields.is_empty() && !presets_only) || action.fields.len() > QUICK_ACTION_FIELDS_MAX
    {
        issues.push(issue(
            "fields",
            "quick_actions.fields_invalid",
            format!(
                "choose 1 to {QUICK_ACTION_FIELDS_MAX} fields, or none for an update action with presets"
            ),
        ));
    }
    if action.presets.len() > QUICK_ACTION_PRESETS_MAX {
        issues.push(issue(
            "presets",
            "quick_actions.presets_invalid",
            format!("set at most {QUICK_ACTION_PRESETS_MAX} presets"),
        ));
    }
    let Some(form) = form else {
        return issues;
    };
    let target_field = action.target_field.as_deref();
    let mut seen = BTreeSet::new();
    for api_name in &action.fields {
        let address = format!("fields.{api_name}");
        if !seen.insert(api_name.as_str()) {
            issues.push(issue(
                address,
                "quick_actions.field_duplicate",
                "choose each field once",
            ));
        } else if let Some((code, detail)) = field_problem(form, target_field, api_name) {
            issues.push(issue(address, code, detail));
        }
    }
    let mut presets = BTreeMap::new();
    for (api_name, raw) in &action.presets {
        let address = format!("presets.{api_name}");
        if let Some((code, detail)) = field_problem(form, target_field, api_name) {
            issues.push(issue(address, code, detail));
            continue;
        }
        let checked = if api_name == "name" {
            values::record_name(raw).map(Value::String)
        } else {
            match form.field(api_name) {
                Some(field) => {
                    values::normalise(field, raw, country).map(|value| value.unwrap_or(Value::Null))
                }
                None => continue,
            }
        };
        match checked {
            Ok(value) => {
                presets.insert(api_name.clone(), value);
            }
            Err(problem) => issues.push(issue(address, problem.code, problem.detail)),
        }
    }
    if let Some(condition) = &action.offered_when {
        issues.extend(check_offered_when(action.kind, object, condition));
    }
    if issues.is_empty() {
        action.presets = presets;
    }
    issues
}

/// Checks an action's `offered_when`: an update action's, naming one of
/// its object's single-value picklists and 1 to 50 of its values, each once.
fn check_offered_when(
    kind: QuickActionKind,
    object: &ObjectDefinition,
    condition: &OfferedWhen,
) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    if kind != QuickActionKind::Update {
        issues.push(issue(
            "offered_when",
            "quick_actions.offered_when_invalid",
            "only update actions are offered by a record's values",
        ));
        return issues;
    }
    let Some(field) = object
        .field(&condition.field)
        .filter(|field| field.is_active() && field.field_type == FieldType::Picklist)
    else {
        issues.push(issue(
            "offered_when.field",
            "quick_actions.offered_when_invalid",
            format!("choose a picklist field of {}", object.api_name),
        ));
        return issues;
    };
    if condition.values.is_empty() || condition.values.len() > OFFERED_WHEN_VALUES_MAX {
        issues.push(issue(
            "offered_when.values",
            "quick_actions.offered_when_invalid",
            format!("choose 1 to {OFFERED_WHEN_VALUES_MAX} values"),
        ));
    }
    let mut seen = BTreeSet::new();
    for value in &condition.values {
        if !seen.insert(value.as_str()) {
            issues.push(issue(
                "offered_when.values",
                "quick_actions.offered_when_invalid",
                "choose each value once",
            ));
        } else if !field.options.iter().any(|option| &option.value == value) {
            issues.push(issue(
                "offered_when.values",
                "quick_actions.offered_when_invalid",
                format!("{} has no value {value}", field.api_name),
            ));
        }
    }
    issues
}

/// Whether `action` is offered on `record` as the member read it: an
/// update action whose condition, if it has one, holds. A condition on a
/// field the member cannot read never holds, as the value is not there.
pub fn offered_on(action: &QuickAction, record: &Record) -> bool {
    action.kind == QuickActionKind::Update
        && action
            .offered_when
            .as_ref()
            .is_none_or(|condition| condition.holds(record.values.get(&condition.field)))
}

/// Whether the caller can complete `action` on the form object `form`
/// (this object for an update action, the child for a create action): every
/// field the action sets without asking, its presets and a create action's
/// reference to the record, is one the caller may change (G5 of ADR 0035).
/// The engine would refuse the save otherwise, so the action is not offered.
/// Fields the form asks for need no check: those the caller cannot read are
/// left out of the form, and those it cannot change are shown read-only.
pub(crate) fn completable(
    access: &ObjectAccess,
    form: &ObjectDefinition,
    action: &QuickAction,
) -> bool {
    action
        .presets
        .keys()
        .map(String::as_str)
        .chain(action.target_field.as_deref())
        .all(|api_name| {
            form.field(api_name)
                .is_none_or(|field| access.field(field).edit)
        })
}

impl ObjectService {
    /// An object's quick actions, by position then name. Anyone who can read
    /// the object sees them (ADR 0032 §3: an action grants nothing); to
    /// anyone else the object is unknown. Members see only the actions they
    /// can complete (see [`completable`]); administrators who manage objects
    /// see every action, to maintain them.
    pub async fn quick_actions(&self, api_name: &str) -> Result<Vec<QuickAction>, ObjectError> {
        let manage = self.caller().can_manage();
        let mut tx = self.begin().await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let access = self.access(tx.as_mut()).await?;
        if !manage && !access.for_object(object.id).read {
            return Err(ObjectError::NotFound);
        }
        let mut actions = Vec::new();
        for action in tx.quick_actions(object.id).await? {
            // A create action whose object is out of service, such as a
            // disabled plugin's (ADR 0033 §2), is hidden with it.
            let target = match action.target_object_id {
                Some(target) => match tx.object_by_id(target).await? {
                    Some(target) if target.is_active() => Some(target),
                    _ => continue,
                },
                None => None,
            };
            let form = match action.kind {
                QuickActionKind::Update => Some(&object),
                QuickActionKind::Create => target.as_ref(),
            };
            if !manage && form.is_some_and(|form| !completable(&access, form, &action)) {
                continue;
            }
            actions.push(action);
        }
        tx.commit().await?;
        Ok(actions)
    }

    /// Runs the update action `action_name` on a record as the member: the
    /// action must be offered on the record at the version they read, and
    /// `input` may set only the fields its form asks for. Its presets are
    /// applied on top, and the save is the normal update, with the member's
    /// permissions, sharing, field-level security, validation rules,
    /// automations and audit, recorded as made by the action.
    pub async fn run_quick_action(
        &self,
        api_name: &str,
        public_id: &str,
        action_name: &str,
        input: RunQuickAction,
        context: MutationContext,
    ) -> Result<Record, ObjectError> {
        let action = self
            .quick_actions(api_name)
            .await?
            .into_iter()
            .find(|action| action.name == action_name && action.kind == QuickActionKind::Update)
            .ok_or(ObjectError::NotFound)?;
        let (record, rights) = self
            .get_record_with_rights(api_name, public_id, false)
            .await?;
        if !rights.edit {
            return Err(ObjectError::PermissionDenied);
        }
        if record.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        if !offered_on(&action, &record) {
            return Err(ObjectError::Conflict(QUICK_ACTION_NOT_OFFERED));
        }
        let mut issues = Vec::new();
        let mut values = Map::new();
        for (key, value) in input.values {
            if action.fields.iter().any(|field| field == &key) {
                values.insert(key, value);
            } else {
                issues.push(issue(
                    format!("values.{key}"),
                    "quick_actions.field_not_in_action",
                    "this action does not ask for this field",
                ));
            }
        }
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        for (key, value) in &action.presets {
            values.insert(key.clone(), value.clone());
        }
        self.update_record(
            api_name,
            public_id,
            input.expected_version,
            &values,
            context.with_source(MutationSource::quick_action(&action.name)),
        )
        .await
    }

    pub async fn create_quick_action(
        &self,
        api_name: &str,
        input: CreateQuickAction,
        context: MutationContext,
    ) -> Result<QuickAction, ObjectError> {
        let mut tx = self.begin().await?;
        // Serialised with field and object deletion, which update or delete
        // the actions that use what they delete.
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let existing = tx.quick_actions(object.id).await?;
        if existing.len() >= QUICK_ACTIONS_PER_OBJECT_MAX {
            return Err(ObjectError::invalid(
                "name",
                "quick_actions.limit_reached",
                format!("an object can have at most {QUICK_ACTIONS_PER_OBJECT_MAX} quick actions"),
            ));
        }
        let mut issues = Vec::new();
        let mut target = None;
        match input.kind {
            QuickActionKind::Update => {
                for (present, address) in [
                    (input.target_object.is_some(), "target_object"),
                    (input.target_field.is_some(), "target_field"),
                ] {
                    if present {
                        issues.push(issue(
                            address,
                            "quick_actions.target_not_allowed",
                            "only create actions have a target",
                        ));
                    }
                }
            }
            QuickActionKind::Create => {
                match input.target_object.as_deref() {
                    None => issues.push(issue(
                        "target_object",
                        "quick_actions.target_required",
                        "choose the object a create action makes records of",
                    )),
                    Some(target_api_name) => {
                        match tx
                            .object_by_api_name(target_api_name)
                            .await?
                            .filter(ObjectDefinition::is_active)
                        {
                            Some(found) => target = Some(found),
                            None => issues.push(issue(
                                "target_object",
                                "quick_actions.target_object_unknown",
                                format!("there is no object {target_api_name}"),
                            )),
                        }
                    }
                }
                if input.target_field.is_none() {
                    issues.push(issue(
                        "target_field",
                        "quick_actions.target_required",
                        "choose the field that points to the current record",
                    ));
                }
            }
        }
        let now = Utc::now();
        let actor = Some(self.caller().user_id());
        let position = match input.position {
            Some(position) => position,
            None => i32::try_from(existing.len()).map_err(|_| ObjectError::Invariant)?,
        };
        let create = input.kind == QuickActionKind::Create;
        let mut action = QuickAction {
            id: Uuid::now_v7(),
            object_id: object.id,
            name: input.name.trim().to_owned(),
            label: input.label.trim().to_owned(),
            kind: input.kind,
            position,
            target_object_id: target.as_ref().map(|target| target.id),
            target_object: target.as_ref().map(|target| target.api_name.clone()),
            target_field: input.target_field.filter(|_| create),
            fields: input.fields,
            presets: input.presets,
            offered_when: input.offered_when,
            message: None,
            owner_plugin: None,
            confirm: false,
            version: 1,
            created_at: now,
            created_by: actor,
            updated_at: now,
            updated_by: actor,
        };
        let country = crate::workspace_settings::workspace_country(tx.as_mut()).await?;
        issues.extend(check_action(&mut action, &object, target.as_ref(), country));
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        tx.insert_quick_action(&action).await?;
        self.record_change(
            tx.as_mut(),
            context,
            Change::QuickActionCreated(&object, &action),
        )
        .await?;
        tx.commit().await?;
        Ok(action)
    }

    pub async fn update_quick_action(
        &self,
        api_name: &str,
        action_name: &str,
        input: UpdateQuickAction,
        context: MutationContext,
    ) -> Result<QuickAction, ObjectError> {
        let mut tx = self.begin().await?;
        let book = tx.label_book().await?;
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let mut action = tx
            .quick_actions(object.id)
            .await?
            .into_iter()
            .find(|action| action.name == action_name)
            .ok_or(ObjectError::NotFound)?;
        if action.version != input.expected_version {
            return Err(ObjectError::VersionConflict);
        }
        if action.owner_plugin.is_some() {
            return Err(ObjectError::Conflict(crate::service::PLUGIN_OWNED));
        }
        if let Some(mut label) = input.label {
            if let Some(book) = &book {
                let mut shown = action.clone();
                book.quick_action(&mut shown);
                crate::translations::unspoken(&mut label, &shown.label, &action.label);
            }
            action.label = label.trim().to_owned();
        }
        if let Some(position) = input.position {
            action.position = position;
        }
        if let Some(fields) = input.fields {
            action.fields = fields;
        }
        if let Some(presets) = input.presets {
            action.presets = presets;
        }
        if let Some(offered_when) = input.offered_when {
            action.offered_when = offered_when;
        }
        let target = match action.target_object_id {
            Some(id) => tx
                .object_by_id(id)
                .await?
                .filter(ObjectDefinition::is_active),
            None => None,
        };
        let mut issues = Vec::new();
        if action.kind == QuickActionKind::Create && target.is_none() {
            issues.push(issue(
                "target_object",
                "quick_actions.target_object_unknown",
                "the object this action creates records of no longer exists",
            ));
        }
        let country = crate::workspace_settings::workspace_country(tx.as_mut()).await?;
        issues.extend(check_action(&mut action, &object, target.as_ref(), country));
        if !issues.is_empty() {
            return Err(ObjectError::Validation(issues));
        }
        action.version += 1;
        action.updated_at = Utc::now();
        action.updated_by = Some(self.caller().user_id());
        if !tx
            .update_quick_action(&action, input.expected_version)
            .await?
        {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(
            tx.as_mut(),
            context,
            Change::QuickActionUpdated(&object, &action),
        )
        .await?;
        tx.commit().await?;
        Ok(action)
    }

    pub async fn delete_quick_action(
        &self,
        api_name: &str,
        action_name: &str,
        expected_version: i64,
        context: MutationContext,
    ) -> Result<QuickAction, ObjectError> {
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;
        let object = self.customisable_object(tx.as_mut(), api_name).await?;
        let action = tx
            .quick_actions(object.id)
            .await?
            .into_iter()
            .find(|action| action.name == action_name)
            .ok_or(ObjectError::NotFound)?;
        if action.owner_plugin.is_some() {
            return Err(ObjectError::Conflict(crate::service::PLUGIN_OWNED));
        }
        if action.version != expected_version
            || !tx.delete_quick_action(action.id, expected_version).await?
        {
            return Err(ObjectError::VersionConflict);
        }
        self.record_change(
            tx.as_mut(),
            context,
            Change::QuickActionDeleted(&object, &action),
        )
        .await?;
        tx.commit().await?;
        Ok(action)
    }

    /// The actions a field's deletion touches: update actions on its object
    /// and create actions whose child object it belongs to, each as it would
    /// be without the field, and whether it goes instead. A create action
    /// whose reference field it is, or an action left with no fields, goes.
    async fn quick_actions_without(
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        field: &FieldDefinition,
    ) -> Result<Vec<(QuickAction, bool)>, ObjectError> {
        let mut affected: Vec<QuickAction> = tx
            .quick_actions(object.id)
            .await?
            .into_iter()
            .filter(|action| action.kind == QuickActionKind::Update)
            .collect();
        affected.extend(
            tx.quick_actions_targeting(object.id)
                .await?
                .into_iter()
                .filter(|action| action.kind == QuickActionKind::Create),
        );
        let api_name = field.api_name.as_str();
        let mut touched = Vec::new();
        for mut action in affected {
            let is_target = action.target_field.as_deref() == Some(api_name);
            let in_fields = action.fields.iter().any(|name| name == api_name);
            let in_presets = action.presets.contains_key(api_name);
            // An action offered by a field's values goes with the field:
            // offering it on every record instead would change what it is.
            let in_condition = action.kind == QuickActionKind::Update
                && action.object_id == object.id
                && action
                    .offered_when
                    .as_ref()
                    .is_some_and(|condition| condition.field == api_name);
            if !is_target && !in_fields && !in_presets && !in_condition {
                continue;
            }
            action.fields.retain(|name| name != api_name);
            action.presets.remove(api_name);
            // An action that asked for fields and loses the last one goes,
            // rather than quietly becoming one that runs at one press.
            let empty = action.fields.is_empty()
                && (in_fields
                    || action.kind == QuickActionKind::Create
                    || action.presets.is_empty());
            touched.push((action, is_target || in_condition || empty));
        }
        Ok(touched)
    }

    /// How many actions the field's deletion would delete, of those on
    /// objects the caller may customise: the others are not theirs to know.
    pub(crate) async fn quick_actions_going_with(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        field: &FieldDefinition,
    ) -> Result<u64, ObjectError> {
        let access = self.access(tx).await?;
        let known = |id: Uuid| self.caller().can_manage() || access.customises(id);
        let going = Self::quick_actions_without(tx, object, field)
            .await?
            .into_iter()
            .filter(|(action, goes)| *goes && known(action.object_id))
            .count();
        u64::try_from(going).map_err(|_| ObjectError::Invariant)
    }

    /// Removes a deleted field from the actions that use it, in the field
    /// deletion's transaction, and deletes those that go with it
    /// ([`quick_actions_without`](Self::quick_actions_without)).
    pub(crate) async fn quick_actions_after_field_deleted(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        field: &FieldDefinition,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let mut owners = BTreeMap::from([(object.id, object.clone())]);
        for (mut action, goes) in Self::quick_actions_without(tx, object, field).await? {
            let owner = match owners.get(&action.object_id) {
                Some(owner) => owner.clone(),
                None => {
                    let owner = tx
                        .object_by_id(action.object_id)
                        .await?
                        .ok_or(ObjectError::Invariant)?;
                    owners.insert(owner.id, owner.clone());
                    owner
                }
            };
            if goes {
                if !tx.delete_quick_action(action.id, action.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                self.record_change(tx, context, Change::QuickActionDeleted(&owner, &action))
                    .await?;
            } else {
                let expected_version = action.version;
                action.version += 1;
                action.updated_at = Utc::now();
                action.updated_by = Some(self.caller().user_id());
                if !tx.update_quick_action(&action, expected_version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                self.record_change(tx, context, Change::QuickActionUpdated(&owner, &action))
                    .await?;
            }
        }
        Ok(())
    }

    /// Deletes, in the transaction that changed it, the create actions
    /// whose reference field is the related-to `field` of `object` and that
    /// belong to an object its allowlist no longer names (ADR 0033 §1).
    pub(crate) async fn quick_actions_after_allowlist_changed(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        field: &FieldDefinition,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let stale: Vec<QuickAction> = tx
            .quick_actions_targeting(object.id)
            .await?
            .into_iter()
            .filter(|action| {
                action.kind == QuickActionKind::Create
                    && action.target_field.as_deref() == Some(field.api_name.as_str())
                    && !points_to(field, action.object_id)
            })
            .collect();
        for action in stale {
            let owner = tx
                .object_by_id(action.object_id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            if !tx.delete_quick_action(action.id, action.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            self.record_change(tx, context, Change::QuickActionDeleted(&owner, &action))
                .await?;
        }
        Ok(())
    }

    /// Deletes, in the object deletion's transaction, the object's own
    /// actions and the create actions of other objects that make its records.
    pub(crate) async fn quick_actions_after_object_deleted(
        &self,
        tx: &mut dyn ObjectTx,
        object: &ObjectDefinition,
        context: MutationContext,
    ) -> Result<(), ObjectError> {
        let own = tx.quick_actions(object.id).await?;
        let targeting: Vec<QuickAction> = tx
            .quick_actions_targeting(object.id)
            .await?
            .into_iter()
            .filter(|action| action.object_id != object.id)
            .collect();
        let mut owners = BTreeMap::from([(object.id, object.clone())]);
        for action in own.into_iter().chain(targeting) {
            let owner = match owners.get(&action.object_id) {
                Some(owner) => owner.clone(),
                None => {
                    let owner = tx
                        .object_by_id(action.object_id)
                        .await?
                        .ok_or(ObjectError::Invariant)?;
                    owners.insert(owner.id, owner.clone());
                    owner
                }
            };
            if !tx.delete_quick_action(action.id, action.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            self.record_change(tx, context, Change::QuickActionDeleted(&owner, &action))
                .await?;
        }
        Ok(())
    }
}

/// A declaration's field name as an API name: `name`, or the plugin's own
/// field.
fn declared_field(plugin_id: &str, short: &str) -> String {
    if short == "name" {
        short.to_owned()
    } else {
        format!("{plugin_id}:{short}")
    }
}

impl ObjectService {
    /// Brings the update actions a plugin keeps on `object` in line with
    /// its declaration, in the installation's transaction: declared actions
    /// are added or changed to match, and the plugin's actions it no longer
    /// declares are deleted. An action of the same name the workspace made
    /// itself is left alone, and so is a declaration that would pass the
    /// object's limit; neither stops the installation.
    pub(crate) async fn put_plugin_quick_actions(
        &self,
        tx: &mut dyn ObjectTx,
        plugin_id: &str,
        object: &ObjectDefinition,
        declared: &plugin_contract::ObjectDecl,
        context: MutationContext,
        installed: &mut crate::PluginObjectsInstalled,
    ) -> Result<(), ObjectError> {
        let existing = tx.quick_actions(object.id).await?;
        let country = crate::workspace_settings::workspace_country(tx).await?;
        let now = Utc::now();
        let actor = Some(self.caller().user_id());
        for stale in existing.iter().filter(|action| {
            action.owner_plugin.as_deref() == Some(plugin_id)
                && !declared
                    .quick_actions
                    .iter()
                    .any(|decl| decl.name == action.name)
        }) {
            if !tx.delete_quick_action(stale.id, stale.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            self.record_change(tx, context, Change::QuickActionDeleted(object, stale))
                .await?;
        }
        let mut count = existing
            .iter()
            .filter(|action| {
                action.owner_plugin.as_deref() != Some(plugin_id)
                    || declared
                        .quick_actions
                        .iter()
                        .any(|decl| decl.name == action.name)
            })
            .count();
        let mut names: BTreeSet<String> = existing
            .iter()
            .map(|action| action.name.clone())
            .chain(declared.quick_actions.iter().map(|decl| decl.name.clone()))
            .collect();
        for (index, decl) in declared.quick_actions.iter().enumerate() {
            let path = format!("{}/quick_actions/{}", declared.name, decl.name);
            let mut current = existing.iter().find(|action| action.name == decl.name);
            let theirs = current.filter(|action| action.owner_plugin.as_deref() != Some(plugin_id));
            // A full object keeps a new action out: skipped, and audited.
            if (current.is_none() || theirs.is_some()) && count >= QUICK_ACTIONS_PER_OBJECT_MAX {
                self.audit_declaration(
                    tx,
                    crate::plugin_objects::QUICK_ACTION_DECLARATION_SKIPPED,
                    object,
                    ("action", &decl.name),
                    serde_json::json!({"plugin": plugin_id, "reason": "quick_actions.limit_reached"}),
                    context,
                )
                .await?;
                installed.skipped.push(path);
                continue;
            }
            // A workspace action of the plugin's name keeps working under a
            // free one, so the plugin's is the one its cards and pages name.
            if let Some(theirs) = theirs {
                let Some(free) =
                    crate::plugin_objects::free_name(&theirs.name, |name| names.contains(name))
                else {
                    return Err(ObjectError::Invariant);
                };
                let mut kept = theirs.clone();
                kept.name = free.clone();
                kept.version = theirs.version + 1;
                kept.updated_at = Utc::now();
                kept.updated_by = Some(self.caller().user_id());
                if !tx.delete_quick_action(theirs.id, theirs.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                tx.insert_quick_action(&kept).await?;
                self.audit_declaration(
                    tx,
                    crate::plugin_objects::QUICK_ACTION_RENAMED,
                    object,
                    ("action", &decl.name),
                    serde_json::json!({"plugin": plugin_id, "renamed_to": free}),
                    context,
                )
                .await?;
                names.insert(free);
                installed.renamed.push(path);
                current = None;
            }
            let mut action = QuickAction {
                id: current.map_or_else(Uuid::now_v7, |action| action.id),
                object_id: object.id,
                name: decl.name.clone(),
                label: decl.label.trim().to_owned(),
                kind: QuickActionKind::Update,
                position: i32::try_from(index).map_err(|_| ObjectError::Invariant)?,
                target_object_id: None,
                target_object: None,
                target_field: None,
                fields: decl
                    .fields
                    .iter()
                    .map(|name| declared_field(plugin_id, name))
                    .collect(),
                presets: decl
                    .presets
                    .iter()
                    .map(|(name, value)| (declared_field(plugin_id, name), value.clone()))
                    .collect(),
                offered_when: decl.offered_when.as_ref().map(|condition| OfferedWhen {
                    field: declared_field(plugin_id, &condition.field),
                    values: condition.values.clone(),
                }),
                // The workspace's own text is kept across upgrades.
                message: decl.message.as_ref().map(|message| {
                    crate::action_messages::declared_message(
                        message,
                        current.and_then(|action| action.message.as_ref()),
                    )
                }),
                owner_plugin: Some(plugin_id.to_owned()),
                confirm: decl.confirm,
                version: current.map_or(1, |action| action.version),
                created_at: current.map_or(now, |action| action.created_at),
                created_by: current.map_or(actor, |action| action.created_by),
                updated_at: now,
                updated_by: actor,
            };
            let mut issues = check_action(&mut action, object, None, country);
            // The workspace's own text, when this upgrade drops it.
            let mut dropped: Option<String> = None;
            if let Some(message) = &action.message {
                // A workspace's own text that the upgraded plugin's fields
                // no longer allow goes back to the plugin's.
                let mut found =
                    crate::action_messages::message_issues(tx, object, &action, message).await?;
                if found.iter().all(|issue| issue.field == "body") && !found.is_empty() {
                    if let Some(message) = action.message.as_mut() {
                        dropped = message.body.take();
                    }
                    found.clear();
                }
                issues.extend(found);
            }
            if !issues.is_empty() {
                return Err(ObjectError::Validation(
                    issues
                        .into_iter()
                        .map(|issue| ValidationIssue {
                            field: format!(
                                "{}/quick_actions/{}/{}",
                                declared.name, decl.name, issue.field
                            ),
                            ..issue
                        })
                        .collect(),
                ));
            }
            match current {
                None => {
                    tx.insert_quick_action(&action).await?;
                    count += 1;
                    self.record_change(tx, context, Change::QuickActionCreated(object, &action))
                        .await?;
                }
                Some(current) => {
                    let unchanged = current.label == action.label
                        && current.position == action.position
                        && current.fields == action.fields
                        && current.presets == action.presets
                        && current.offered_when == action.offered_when
                        && current.confirm == action.confirm
                        && current.message == action.message;
                    if unchanged {
                        continue;
                    }
                    action.version = current.version + 1;
                    if !tx.update_quick_action(&action, current.version).await? {
                        return Err(ObjectError::VersionConflict);
                    }
                    self.record_change(tx, context, Change::QuickActionUpdated(object, &action))
                        .await?;
                    // Text a workspace wrote for its clients does not go
                    // without a trace.
                    if let Some(before) = dropped.as_deref() {
                        self.record_change(
                            tx,
                            context,
                            Change::QuickActionMessageChanged(
                                object,
                                &action,
                                crate::action_messages::MessageChange {
                                    reason: "upgrade",
                                    before: Some(before),
                                    after: None,
                                },
                            ),
                        )
                        .await?;
                    }
                }
            }
        }
        Ok(())
    }
}
