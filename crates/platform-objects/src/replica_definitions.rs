//! A synced device's definitions (ADR 0024 §3). When the server's metadata
//! version moves, the device takes the objects, fields, validation rules
//! and quick actions (ADR 0032 §5) the server describes, as the server has
//! them, before it applies record changes made under them. The server's API names and key prefixes are
//! kept, so records and device-assigned ids (ADR 0031) mean the same on
//! both sides; the replica keeps its own internal ids.

use crate::service::{reindex, ObjectService};
use crate::{
    AccessFlags, DefinitionStatus, DeleteBehaviour, FieldDefinition, FieldGovernance, FieldType,
    NameFrom, ObjectDefinition, ObjectError, ObjectTx, Origin, PicklistOption, QuickAction,
    QuickActionKind, RolePermission, Rollup, RollupFunction, SharingModel, ValidationRule,
};
use chrono::Utc;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// An object as the server describes it to the member, with the member's
/// effective access to it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteObject {
    pub api_name: String,
    pub label: String,
    pub plural_label: String,
    pub description: Option<String>,
    pub origin: Origin,
    pub owner_plugin: Option<String>,
    pub key_prefix: String,
    pub name_label: String,
    pub sharing_model: SharingModel,
    pub grant_hierarchy: bool,
    pub track_history: bool,
    pub searchable: bool,
    pub in_navigation: bool,
    /// Whether records have notes (ADR 0051 §4); the server sends none
    /// while they are off.
    pub notes_enabled: bool,
    /// The picklist field the path and board use (ADR 0037 §2).
    pub path_field: Option<String>,
    /// The fields that say when a record is scheduled (ADR 0041 §4), so the
    /// device offers the same Reschedule.
    pub calendar_start: Option<String>,
    pub calendar_end: Option<String>,
    /// The fields the record name is composed from (ADR 0035 G17), so the
    /// device composes names offline as the server does.
    pub name_from: Option<NameFrom>,
    /// How names are numbered (ADR 0045 E4), so the device gives offline
    /// records a provisional name and leaves the number to the server.
    pub name_auto: Option<crate::NameAuto>,
    /// The records the device always keeps in full (ADR 0041 §8), kept
    /// with the definition so storage tiers never move them off the phone.
    pub device_pin: Option<crate::DevicePin>,
    pub version: i64,
    pub access: AccessFlags,
    /// Active fields in display order.
    pub fields: Vec<RemoteField>,
    /// The object's validation rules; `None` when the server does not show
    /// them to the member, which leaves the replica's rules as they are.
    pub rules: Option<Vec<RemoteRule>>,
    /// The object's quick actions (ADR 0032 §5); `None` when the server
    /// does not show them to the member, which leaves the replica's actions
    /// as they are.
    pub quick_actions: Option<Vec<RemoteQuickAction>>,
    /// The object's active before-save automations (ADR 0024 §3), which
    /// run on the device too, so what they set offline is set with the
    /// device's clock and data; the server runs them again on push and
    /// decides. `None` when the server does not show them, which leaves the
    /// replica's as they are.
    pub automations: Option<Vec<RemoteAutomation>>,
    /// The object's assistant policy (ADR 0034 §4). `None` when the server
    /// did not send one, which the replica takes as everything off: the
    /// policy only narrows, so a missing one never widens what the
    /// device's assistant bridge offers.
    pub assistant: Option<RemoteAssistantPolicy>,
}

/// An object's assistant policy by API names, as the server lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteAssistantPolicy {
    pub exposed: bool,
    pub writable: bool,
    pub indexable: bool,
    /// Fields whose values never enter the OS index; `name` is the record
    /// name.
    pub excluded_fields: Vec<String>,
    /// Quick actions offered to assistants, by name.
    pub offered_actions: Vec<String>,
    pub version: i64,
}

impl From<&crate::AssistantPolicy> for RemoteAssistantPolicy {
    fn from(policy: &crate::AssistantPolicy) -> Self {
        Self {
            exposed: policy.exposed,
            writable: policy.writable,
            indexable: policy.indexable,
            excluded_fields: policy.excluded_fields.clone(),
            offered_actions: policy.offered_actions.clone(),
            version: policy.version,
        }
    }
}

/// The workspace's assistant switch, as the server sends it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoteAssistantSettings {
    pub enabled: bool,
    pub version: i64,
}

impl RemoteObject {
    /// The description a server's engine gives of one of its objects, as
    /// its API renders it.
    pub fn from_definition(
        object: &ObjectDefinition,
        access: AccessFlags,
        rules: Option<&[ValidationRule]>,
    ) -> Self {
        Self {
            api_name: object.api_name.clone(),
            label: object.label.clone(),
            plural_label: object.plural_label.clone(),
            description: object.description.clone(),
            origin: object.origin,
            owner_plugin: object.owner_plugin.clone(),
            key_prefix: object.key_prefix.clone(),
            name_label: object.name_label.clone(),
            sharing_model: object.sharing_model,
            grant_hierarchy: object.grant_hierarchy,
            track_history: object.track_history,
            searchable: object.searchable,
            in_navigation: object.in_navigation,
            notes_enabled: object.notes_enabled,
            path_field: object.path_field.clone(),
            calendar_start: object.calendar_start.clone(),
            calendar_end: object.calendar_end.clone(),
            name_from: object.name_from.clone(),
            name_auto: object.name_auto.clone(),
            device_pin: object.device_pin.clone(),
            version: object.version,
            access,
            fields: object
                .fields
                .iter()
                .filter(|field| field.is_active())
                .map(|field| RemoteField {
                    api_name: field.api_name.clone(),
                    label: field.label.clone(),
                    description: field.description.clone(),
                    field_type: field.field_type,
                    origin: field.origin,
                    required: field.required,
                    unique: field.unique,
                    indexed: field.is_indexed(),
                    searchable: field.searchable,
                    track_history: field.track_history,
                    max_length: field.max_length,
                    scale: field.scale,
                    options: field.options.clone(),
                    default_value: field.default_value.clone(),
                    reference_object: field.reference_object.clone(),
                    reference_objects: field.reference_objects.clone(),
                    delete_behaviour: field.delete_behaviour,
                    hierarchy: field.hierarchy,
                    shown_for: field.shown_for.clone(),
                    lookup_filter: field.lookup_filter.clone(),
                    read_permission: field.read_permission.clone(),
                    write_permission: field.write_permission.clone(),
                    read_only: field.read_only,
                    formula: field.formula.clone(),
                    formula_type: field.formula_type,
                    rollup: field.rollup.as_ref().map(|rollup| RemoteRollup {
                        function: rollup.function,
                        object: rollup.object.clone(),
                        relationship: rollup.relationship.clone(),
                        field: rollup.field.clone(),
                    }),
                    position: field.position,
                    version: field.version,
                })
                .collect(),
            rules: rules.map(|rules| {
                rules
                    .iter()
                    .map(|rule| RemoteRule {
                        name: rule.name.clone(),
                        description: rule.description.clone(),
                        condition: rule.condition.clone(),
                        message: rule.message.clone(),
                        error_field: rule.error_field.clone(),
                        active: rule.active,
                        version: rule.version,
                    })
                    .collect()
            }),
            quick_actions: None,
            automations: None,
            assistant: None,
        }
    }

    /// The same description with the object's assistant policy, as the
    /// server's `GET /objects/assistant-policy` lists it.
    pub fn with_assistant_policy(mut self, policy: &crate::AssistantPolicy) -> Self {
        self.assistant = Some(policy.into());
        self
    }

    /// The same description with the object's quick actions, as the
    /// server's `GET /objects/{object}/quick-actions` lists them.
    pub fn with_quick_actions(mut self, actions: &[QuickAction]) -> Self {
        self.quick_actions = Some(
            actions
                .iter()
                .map(|action| RemoteQuickAction {
                    name: action.name.clone(),
                    label: action.label.clone(),
                    kind: action.kind,
                    position: action.position,
                    target_object: action.target_object.clone(),
                    target_field: action.target_field.clone(),
                    fields: action.fields.clone(),
                    presets: action.presets.clone(),
                    offered_when: action.offered_when.clone(),
                    owner_plugin: action.owner_plugin.clone(),
                    confirm: action.confirm,
                    message: action.message.clone(),
                    version: action.version,
                })
                .collect(),
        );
        self
    }
}

/// A roll-up summary by API names, as the server describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteRollup {
    pub function: RollupFunction,
    pub object: String,
    pub relationship: String,
    pub field: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteField {
    pub api_name: String,
    pub label: String,
    pub description: Option<String>,
    pub field_type: FieldType,
    pub origin: Origin,
    pub required: bool,
    pub unique: bool,
    pub indexed: bool,
    pub searchable: bool,
    pub track_history: bool,
    pub max_length: Option<i32>,
    pub scale: Option<i32>,
    pub options: Vec<PicklistOption>,
    pub default_value: Option<Value>,
    pub reference_object: Option<String>,
    /// A related-to field's allowlist, by API name.
    pub reference_objects: Vec<String>,
    pub delete_behaviour: Option<DeleteBehaviour>,
    /// Whether the lookup forms a hierarchy (ADR 0045 E3): the replica
    /// checks writes for cycles and depth as the server does.
    pub hierarchy: bool,
    /// When forms show the field (ADR 0045 E5), and so whether a required
    /// field is required on the device.
    pub shown_for: Option<crate::ShownFor>,
    pub lookup_filter: Option<String>,
    pub formula: Option<String>,
    pub formula_type: Option<FieldType>,
    pub rollup: Option<RemoteRollup>,
    /// The field's read and write permissions (G5): the replica applies
    /// them to the member exactly as the server does.
    pub read_permission: Option<String>,
    pub write_permission: Option<String>,
    /// Shown but never changed (ADR 0035 slice 3): the replica refuses
    /// writes to it as the server does. Absent from older servers.
    pub read_only: bool,
    pub position: i32,
    pub version: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RemoteRule {
    pub name: String,
    pub description: Option<String>,
    pub condition: String,
    pub message: String,
    pub error_field: Option<String>,
    pub active: bool,
    pub version: i64,
}

/// A quick action by API names, as the server lists it (ADR 0032).
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteQuickAction {
    pub name: String,
    pub label: String,
    pub kind: QuickActionKind,
    pub position: i32,
    /// The child object a create action makes records of.
    pub target_object: Option<String>,
    /// The field on the child object set to the current record.
    pub target_field: Option<String>,
    pub fields: Vec<String>,
    pub presets: BTreeMap<String, Value>,
    /// When an update action is offered on a record.
    pub offered_when: Option<crate::OfferedWhen>,
    /// The plugin that declared it, as the server answers `plugin`.
    pub owner_plugin: Option<String>,
    /// It always asks for a second press before it runs.
    pub confirm: bool,
    /// The message an update action prepares once it has run.
    pub message: Option<crate::ActionMessage>,
    pub version: i64,
}

/// A before-save automation by API names, as the server lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteAutomation {
    pub name: String,
    pub description: Option<String>,
    pub trigger: crate::AutomationTrigger,
    pub condition: Option<String>,
    pub actions: Vec<crate::AutomationAction>,
    pub version: i64,
}

/// What taking the server's definitions changed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefinitionsApplied {
    /// Objects added, changed or retired, by API name.
    pub objects: Vec<String>,
    /// Fields added, changed or retired, as `object.field`.
    pub fields: Vec<String>,
    /// Validation rules added, changed or removed, as `object.rule`.
    pub rules: Vec<String>,
    /// Validation rules the replica cannot check, as `object.rule`: their
    /// condition names a field the replica leaves out, such as a lookup to
    /// an object the member cannot read. The server checks them on push.
    pub deferred_rules: Vec<String>,
    /// Quick actions added, changed or removed, as `object.action`.
    pub quick_actions: Vec<String>,
    /// Quick actions the replica cannot offer, as `object.action`: a field
    /// they ask for or preset, or for a create action its object or
    /// reference field, is not on the replica, such as a lookup to an object
    /// the member cannot read or an object suspended with its plugin. They
    /// stay with the server, and come back when what they need does.
    pub deferred_quick_actions: Vec<String>,
    /// Before-save automations added, changed or removed, as
    /// `object.automation`.
    pub automations: Vec<String>,
    /// Before-save automations the replica cannot run, as
    /// `object.automation`: they do not compile against the replica's
    /// definitions. The server runs them on push.
    pub deferred_automations: Vec<String>,
    /// Assistant policies that changed, by object API name, and
    /// `workspace` when the switch did (ADR 0034 §4).
    pub assistant_policy: Vec<String>,
}

impl DefinitionsApplied {
    /// Whether anything changed; rules and quick actions deferred to the
    /// server change nothing on the replica.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
            && self.fields.is_empty()
            && self.rules.is_empty()
            && self.quick_actions.is_empty()
            && self.automations.is_empty()
            && self.assistant_policy.is_empty()
    }
}

impl ObjectService {
    /// Makes the replica's definitions the server's: `objects` is every
    /// object the server describes to the member. Objects and fields the
    /// server no longer describes are retired, as deleting them would, and
    /// rules and quick actions it no longer has are removed, with the quick
    /// actions of retired objects. Only a replica's engine may, and
    /// it needs no `objects.manage`: the server already decided. Nothing is
    /// logged and the metadata version does not move; the device stores the
    /// server's version with `record_pull` once its records follow.
    ///
    /// The member's access to each object is granted to every role of the
    /// replica's caller. Every record a replica holds was sent because the
    /// member may read it, so read access covers all of them; what the
    /// member may change is decided again by the server on push.
    pub async fn apply_remote_definitions(
        &self,
        objects: &[RemoteObject],
    ) -> Result<DefinitionsApplied, ObjectError> {
        self.apply_remote_definitions_with(objects, None).await
    }

    /// [`Self::apply_remote_definitions`] with the workspace's assistant
    /// switch, which `None` leaves as it is. Each object's assistant policy
    /// travels with it (ADR 0034 §4), resolved to the replica's own fields
    /// and quick actions: excluded fields and offered actions the replica
    /// does not hold are left out, which only ever narrows.
    pub async fn apply_remote_definitions_with(
        &self,
        objects: &[RemoteObject],
        assistant: Option<RemoteAssistantSettings>,
    ) -> Result<DefinitionsApplied, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut applied = DefinitionsApplied::default();
        let actor = self.caller().user_id();
        let mut tx = self.begin().await?;
        tx.lock_metadata().await?;

        // Objects first, so fields can point at any of them.
        let mut ids: BTreeMap<String, Uuid> = BTreeMap::new();
        // Objects whose notes were turned on or off (ADR 0051 §4).
        let mut notes_switched = BTreeSet::new();
        // Objects the device holds from now on.
        let mut newly_held = BTreeSet::new();
        for remote in objects {
            let before = tx.object_by_api_name(&remote.api_name).await?;
            let id = put_object(tx.as_mut(), remote, actor, &mut applied).await?;
            match before {
                // The device holds the object from now on: the change log
                // has already passed its records, so they are read in full,
                // and the mark stays until every page is stored, however
                // many syncs that takes.
                Some(before) if before.is_active() => {
                    if before.notes_enabled != remote.notes_enabled {
                        notes_switched.insert(id);
                    }
                }
                _ => {
                    tx.set_record_load(id, true).await?;
                    newly_held.insert(id);
                }
            }
            ids.insert(remote.api_name.clone(), id);
        }
        let described: BTreeSet<&str> = objects.iter().map(|o| o.api_name.as_str()).collect();
        let mut undescribed = Vec::new();
        let mut retired_objects = Vec::new();
        for local in tx.list_objects().await? {
            if !described.contains(local.api_name.as_str()) {
                undescribed.push(local.clone());
            }
            if local.is_active() && !described.contains(local.api_name.as_str()) {
                let mut retired = local.clone();
                retired.status = DefinitionStatus::Deleted;
                retired.updated_at = Utc::now();
                if !tx.update_object(&retired, local.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                // Nothing of a retired object is read again.
                tx.set_record_load(local.id, false).await?;
                retired_objects.push(crate::RetiredObject {
                    api_name: local.api_name.clone(),
                    owner_plugin: local.owner_plugin.clone(),
                });
                applied.objects.push(local.api_name);
            }
        }

        // Fields that name no other field first, then roll-ups, which name
        // the detail object's master-detail field and summarised field.
        let mut changed_objects = BTreeSet::new();
        // Objects that lost a field's values in this pass.
        let mut scrubbed = BTreeSet::new();
        // Nothing of a retired field's values stays (ADR 0024 §4): they go
        // when the field is retired, below. A device that retired fields
        // before that was so still holds their values, and loses them
        // here, once, before any of those fields returns: a field that
        // returns starts with no value, its values being the server's to
        // send.
        if !tx.retired_fields_scrubbed().await? {
            for object in tx.list_objects().await? {
                for field in tx.retired_fields(object.id).await? {
                    tx.scrub_field_values(&object, &field, actor).await?;
                    scrubbed.insert(object.api_name.clone());
                }
            }
            tx.set_retired_fields_scrubbed().await?;
        }
        for rollups in [false, true] {
            for remote in objects {
                let object_id = ids
                    .get(&remote.api_name)
                    .copied()
                    .ok_or(ObjectError::Invariant)?;
                for field in remote
                    .fields
                    .iter()
                    .filter(|field| field.rollup.is_some() == rollups)
                {
                    let put = put_field(tx.as_mut(), object_id, field, &ids, actor).await?;
                    if put == FieldPut::Unchanged {
                        continue;
                    }
                    // A field the device holds only now may already have
                    // values on the server, and making it readable to the
                    // member moved no record's version, nor always the
                    // field's: the object's records are read again, as
                    // those of an object the device newly holds are.
                    if put == FieldPut::Arrived && !newly_held.contains(&object_id) {
                        tx.set_record_load(object_id, true).await?;
                    }
                    changed_objects.insert(object_id);
                    applied
                        .fields
                        .push(format!("{}.{}", remote.api_name, field.api_name));
                }
            }
        }
        for remote in objects {
            let object_id = ids
                .get(&remote.api_name)
                .copied()
                .ok_or(ObjectError::Invariant)?;
            let local = tx
                .object_by_id(object_id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            let described: BTreeSet<&str> =
                remote.fields.iter().map(|f| f.api_name.as_str()).collect();
            for field in &local.fields {
                if described.contains(field.api_name.as_str()) {
                    continue;
                }
                let mut retired = field.clone();
                retired.status = DefinitionStatus::Deleted;
                retired.version += 1;
                retired.updated_at = Utc::now();
                retired.updated_by = Some(actor);
                if !tx.update_field(&retired, field.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
                tx.drop_field_index(field.id).await?;
                // Its values leave the device with it: the server deleted
                // the field, or the member may no longer read it (ADR 0024
                // §4). The member's unsent edits to it go too, with their
                // merge bases, so nothing of it is pushed or merged later.
                // The changes that go are counted for the member's next
                // notice (ADR 0036 §5.5).
                tx.scrub_field_values(&local, field, actor).await?;
                scrubbed.insert(local.api_name.clone());
                changed_objects.insert(object_id);
                applied
                    .fields
                    .push(format!("{}.{}", remote.api_name, field.api_name));
            }
            if let Some(rules) = &remote.rules {
                put_rules(tx.as_mut(), &local, rules, actor, &mut applied).await?;
            }
            for role_id in self.caller().role_ids() {
                tx.set_object_permission(
                    object_id,
                    &RolePermission {
                        role_id: *role_id,
                        access: replica_access(remote.access),
                    },
                    actor,
                )
                .await?;
            }
        }

        // Quick actions last: a create action names another object's fields,
        // which are now as the server describes them. An object no longer
        // described keeps no actions; nothing on the device could run them.
        for remote in objects {
            let Some(actions) = &remote.quick_actions else {
                continue;
            };
            let object_id = ids
                .get(&remote.api_name)
                .copied()
                .ok_or(ObjectError::Invariant)?;
            let local = tx
                .object_by_id(object_id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            put_quick_actions(tx.as_mut(), &local, actions, actor, &mut applied).await?;
        }
        for local in &undescribed {
            put_quick_actions(tx.as_mut(), local, &[], actor, &mut applied).await?;
        }

        // Before-save automations after every object's fields, since a
        // formula may follow a lookup to another object.
        for remote in objects {
            let Some(automations) = &remote.automations else {
                continue;
            };
            let object_id = ids
                .get(&remote.api_name)
                .copied()
                .ok_or(ObjectError::Invariant)?;
            let local = tx
                .object_by_id(object_id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            put_automations(tx.as_mut(), &local, automations, actor, &mut applied).await?;
        }

        // The assistant policy last: it names fields and quick actions,
        // which are now as the server describes them.
        if let Some(settings) = assistant {
            put_assistant_settings(tx.as_mut(), settings, actor, &mut applied).await?;
        }
        for remote in objects {
            let object_id = ids
                .get(&remote.api_name)
                .copied()
                .ok_or(ObjectError::Invariant)?;
            let local = tx
                .object_by_id(object_id)
                .await?
                .ok_or(ObjectError::Invariant)?;
            let policy = remote.assistant.clone().unwrap_or_default();
            put_assistant_policy(tx.as_mut(), &local, &policy, actor, &mut applied).await?;
        }

        // Notes turned off leave the device: the server keeps them, and
        // sends them again once they are turned back on (ADR 0051 §4).
        // Turning them on moves no record's version, so the object is marked
        // here, with the setting, for its records to be read again, as one
        // the device newly holds is.
        for object_id in &notes_switched {
            let Some(object) = tx.object_by_id(*object_id).await? else {
                continue;
            };
            if object.notes_enabled {
                tx.set_record_load(object.id, true).await?;
            } else {
                for id in tx.record_ids(object.id).await? {
                    let Some(mut record) = tx.record_by_id(id).await? else {
                        continue;
                    };
                    if record.notes.take().is_some()
                        && !tx.update_record(&record, record.version).await?
                    {
                        return Err(ObjectError::VersionConflict);
                    }
                }
            }
        }
        changed_objects.extend(notes_switched);
        // Index rows, search terms and stored formula values follow the
        // fields as they now are.
        for object_id in changed_objects {
            if let Some(object) = tx.object_by_id(object_id).await? {
                reindex(tx.as_mut(), &object).await?;
            }
        }
        // The member's unsent edits to fields they may read but no longer
        // change go back to them (ADR 0024 §3), under the definitions and
        // the member's permissions as they now are.
        let mut returned = self.return_unwritable_edits(tx.as_mut()).await?;
        scrubbed.extend(returned.iter().map(|edits| edits.object.clone()));
        returned.extend(
            self.release_automatic_conflicts(tx.as_mut(), &scrubbed)
                .await?,
        );
        tx.commit().await?;
        // The records whose values changed, for the change feed.
        for edits in returned {
            self.observe(crate::ReplicaEvent::RecordStored {
                object: edits.object,
                record: edits.record,
                deleted: edits.deleted,
            });
        }
        if !retired_objects.is_empty() {
            self.observe(crate::ReplicaEvent::ObjectsRetired {
                objects: retired_objects,
            });
        }
        Ok(applied)
    }

    /// The objects whose records the replica has still to read in full, by
    /// API name: ones it newly holds, or whose notes were turned back on. A
    /// mark on an object the replica no longer holds is dropped instead.
    pub async fn pending_record_loads(&self) -> Result<Vec<String>, ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        let mut objects = Vec::new();
        for id in tx.record_loads().await? {
            match tx.object_by_id(id).await? {
                Some(object) if object.is_active() => {
                    objects.push(object.api_name);
                }
                _ => tx.set_record_load(id, false).await?,
            }
        }
        tx.commit().await?;
        Ok(objects)
    }

    /// Marks an object's records as read in full, once every page of them
    /// is stored.
    pub async fn finish_record_load(&self, api_name: &str) -> Result<(), ObjectError> {
        if !self.is_replica() {
            return Err(ObjectError::PermissionDenied);
        }
        let mut tx = self.begin().await?;
        if let Some(object) = tx.object_by_api_name(api_name).await? {
            tx.set_record_load(object.id, false).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// The member reads every record the replica holds; the rest is as the
/// server grants it.
fn replica_access(access: AccessFlags) -> AccessFlags {
    AccessFlags {
        view_all: access.view_all || access.read,
        ..access
    }
    .normalised()
}

async fn put_object(
    tx: &mut dyn ObjectTx,
    remote: &RemoteObject,
    actor: Uuid,
    applied: &mut DefinitionsApplied,
) -> Result<Uuid, ObjectError> {
    let now = Utc::now();
    match tx.object_by_api_name(&remote.api_name).await? {
        None => {
            let object = ObjectDefinition {
                id: Uuid::now_v7(),
                api_name: remote.api_name.clone(),
                label: remote.label.clone(),
                plural_label: remote.plural_label.clone(),
                description: remote.description.clone(),
                origin: remote.origin,
                owner_plugin: remote.owner_plugin.clone(),
                key_prefix: remote.key_prefix.clone(),
                name_label: remote.name_label.clone(),
                sharing_model: remote.sharing_model,
                grant_hierarchy: remote.grant_hierarchy,
                track_history: remote.track_history,
                searchable: remote.searchable,
                in_navigation: remote.in_navigation,
                notes_enabled: remote.notes_enabled,
                path_field: remote.path_field.clone(),
                calendar_start: remote.calendar_start.clone(),
                calendar_end: remote.calendar_end.clone(),
                name_from: remote.name_from.clone(),
                name_auto: remote.name_auto.clone(),
                device_pin: remote.device_pin.clone(),
                status: DefinitionStatus::Active,
                suspended: false,
                dormant: false,
                resource: None,
                suspended_fields: Default::default(),
                version: remote.version.max(1),
                created_at: now,
                created_by: Some(actor),
                updated_at: now,
                updated_by: Some(actor),
                fields: Vec::new(),
            };
            tx.insert_object(&object).await?;
            applied.objects.push(remote.api_name.clone());
            Ok(object.id)
        }
        Some(local) => {
            if local.key_prefix != remote.key_prefix {
                // The replica's records would carry ids the server does not
                // recognise; the device starts its replica again.
                return Err(ObjectError::Conflict("sync.definitions_diverged"));
            }
            let mut object = local.clone();
            object.label = remote.label.clone();
            object.plural_label = remote.plural_label.clone();
            object.description = remote.description.clone();
            object.name_label = remote.name_label.clone();
            object.sharing_model = remote.sharing_model;
            object.grant_hierarchy = remote.grant_hierarchy;
            object.track_history = remote.track_history;
            object.searchable = remote.searchable;
            object.in_navigation = remote.in_navigation;
            object.notes_enabled = remote.notes_enabled;
            object.path_field = remote.path_field.clone();
            object.calendar_start = remote.calendar_start.clone();
            object.calendar_end = remote.calendar_end.clone();
            // The server renames its records when this changes; the
            // renamed records reach the device through sync.
            object.name_from = remote.name_from.clone();
            object.name_auto = remote.name_auto.clone();
            object.device_pin = remote.device_pin.clone();
            object.status = DefinitionStatus::Active;
            object.version = remote.version.max(1);
            if object == local {
                return Ok(local.id);
            }
            object.updated_at = now;
            object.updated_by = Some(actor);
            if !tx.update_object(&object, local.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            applied.objects.push(remote.api_name.clone());
            Ok(local.id)
        }
    }
}

/// What [`put_field`] did with a field the server describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldPut {
    Unchanged,
    Changed,
    /// The replica holds the field from now on: a new one, or one it had
    /// retired. The server may already hold values of it.
    Arrived,
}

/// Adds or changes one field.
async fn put_field(
    tx: &mut dyn ObjectTx,
    object_id: Uuid,
    remote: &RemoteField,
    ids: &BTreeMap<String, Uuid>,
    actor: Uuid,
) -> Result<FieldPut, ObjectError> {
    let object = tx
        .object_by_id(object_id)
        .await?
        .ok_or(ObjectError::Invariant)?;
    // A device takes no files from a server yet (ADR 0055 §11).
    if remote.field_type.holds_files() {
        return Ok(FieldPut::Unchanged);
    }
    // The field by name, a retired one included: its name stays taken, so
    // one the server describes again is brought back, not added.
    let retired = match object.field(&remote.api_name) {
        Some(_) => None,
        None => tx
            .retired_fields(object_id)
            .await?
            .into_iter()
            .find(|field| field.api_name == remote.api_name),
    };
    let held = object.field(&remote.api_name).or(retired.as_ref());
    // A lookup to an object the member cannot read, or a roll-up of one,
    // has nothing on the device to point at: the replica leaves the field
    // out, as it does any field it does not define.
    let reference_object_id = match remote.reference_object.as_deref() {
        Some(target) => match ids.get(target) {
            Some(id) => Some(*id),
            None => return Ok(FieldPut::Unchanged),
        },
        None => None,
    };
    // A related-to field allows, on the device, the objects of its
    // allowlist the replica holds; the server decides any other target on
    // push (ADR 0033 §1). A new one that allows none of them is left out
    // like a lookup to an object the member cannot read. One already here
    // keeps an empty allowlist instead of retiring, so nothing new can be
    // chosen locally and a later allowlist or access change brings its
    // targets back.
    let allowed: Vec<(Uuid, String)> = remote
        .reference_objects
        .iter()
        .filter_map(|name| ids.get(name).map(|id| (*id, name.clone())))
        .collect();
    if remote.field_type == FieldType::RelatedTo
        && allowed.is_empty()
        && held.is_none_or(|field| !field.is_active())
    {
        return Ok(FieldPut::Unchanged);
    }
    let reference_object_ids: Vec<Uuid> = allowed.iter().map(|(id, _)| *id).collect();
    let reference_objects: Vec<String> = allowed.into_iter().map(|(_, name)| name).collect();
    let rollup = match &remote.rollup {
        Some(rollup) => match resolve_rollup(tx, rollup, ids).await? {
            Some(rollup) => Some(rollup),
            None => return Ok(FieldPut::Unchanged),
        },
        None => None,
    };
    let now = Utc::now();
    match held {
        None => {
            let field = FieldDefinition {
                id: Uuid::now_v7(),
                object_id,
                api_name: remote.api_name.clone(),
                label: remote.label.clone(),
                description: remote.description.clone(),
                field_type: remote.field_type,
                origin: remote.origin,
                required: remote.required,
                unique: remote.unique,
                indexed: remote.indexed,
                searchable: remote.searchable,
                track_history: remote.track_history,
                max_length: remote.max_length,
                scale: remote.scale,
                options: remote.options.clone(),
                default_value: remote.default_value.clone(),
                reference_object_id,
                reference_object: remote.reference_object.clone(),
                reference_object_ids,
                reference_objects,
                delete_behaviour: remote.delete_behaviour,
                hierarchy: remote.hierarchy,
                shown_for: remote.shown_for.clone(),
                extensible: false,
                lookup_filter: remote.lookup_filter.clone(),
                read_permission: remote.read_permission.clone(),
                write_permission: remote.write_permission.clone(),
                // Governance stays on the server (G9).
                governance: FieldGovernance::default(),
                read_only: remote.read_only,
                formula: remote.formula.clone(),
                formula_type: remote.formula_type,
                rollup,
                position: remote.position,
                status: DefinitionStatus::Active,
                version: remote.version.max(1),
                created_at: now,
                created_by: Some(actor),
                updated_at: now,
                updated_by: Some(actor),
                plugin_settings: None,
            };
            tx.insert_field(&field).await?;
            Ok(FieldPut::Arrived)
        }
        Some(local) => {
            if local.field_type != remote.field_type {
                // A field's type never changes on the server (ADR 0015).
                return Err(ObjectError::Conflict("sync.definitions_diverged"));
            }
            let mut field = local.clone();
            field.label = remote.label.clone();
            field.description = remote.description.clone();
            field.required = remote.required;
            field.indexed = remote.indexed;
            field.searchable = remote.searchable;
            field.track_history = remote.track_history;
            field.max_length = remote.max_length;
            field.options = remote.options.clone();
            field.default_value = remote.default_value.clone();
            field.lookup_filter = remote.lookup_filter.clone();
            field.shown_for = remote.shown_for.clone();
            field.read_permission = remote.read_permission.clone();
            field.write_permission = remote.write_permission.clone();
            field.read_only = remote.read_only;
            field.reference_object_ids = reference_object_ids;
            field.reference_objects = reference_objects;
            field.formula = remote.formula.clone();
            field.position = remote.position;
            field.version = remote.version.max(1);
            // A retired field the server describes again comes back. What
            // it points at never changes (ADR 0015), and the replica's
            // objects keep their ids while retired.
            let returned = !local.is_active();
            if returned {
                field.status = DefinitionStatus::Active;
            }
            if field == *local {
                return Ok(FieldPut::Unchanged);
            }
            field.updated_at = now;
            field.updated_by = Some(actor);
            if !tx.update_field(&field, local.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            Ok(if returned {
                FieldPut::Arrived
            } else {
                FieldPut::Changed
            })
        }
    }
}

async fn resolve_rollup(
    tx: &mut dyn ObjectTx,
    rollup: &RemoteRollup,
    ids: &BTreeMap<String, Uuid>,
) -> Result<Option<Rollup>, ObjectError> {
    let Some(detail_id) = ids.get(&rollup.object) else {
        return Ok(None);
    };
    let detail = tx
        .object_by_id(*detail_id)
        .await?
        .ok_or(ObjectError::Invariant)?;
    let Some(relationship) = detail.field(&rollup.relationship) else {
        return Ok(None);
    };
    let field_id = match rollup.field.as_deref() {
        Some(name) => match detail.field(name) {
            Some(field) => Some(field.id),
            None => return Ok(None),
        },
        None => None,
    };
    Ok(Some(Rollup {
        function: rollup.function,
        relationship_id: relationship.id,
        field_id,
        object: rollup.object.clone(),
        relationship: rollup.relationship.clone(),
        field: rollup.field.clone(),
    }))
}

async fn put_rules(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    remote: &[RemoteRule],
    actor: Uuid,
    applied: &mut DefinitionsApplied,
) -> Result<(), ObjectError> {
    let now = Utc::now();
    let local: BTreeMap<String, ValidationRule> = tx
        .validation_rules(object.id)
        .await?
        .into_iter()
        .map(|rule| (rule.name.clone(), rule))
        .collect();
    // Rules are checked against the object as the replica now defines it.
    // One that names a field the replica leaves out could not be checked
    // offline and would refuse every save, so it stays with the server.
    let current = tx
        .object_by_id(object.id)
        .await?
        .ok_or(ObjectError::Invariant)?;
    let reachable = crate::rules::rule_objects(tx, &current).await?;
    let mut kept = Vec::new();
    for rule in remote {
        if crate::rules::compiles(&rule.condition, &current, &reachable) {
            kept.push(rule);
        } else {
            applied
                .deferred_rules
                .push(format!("{}.{}", object.api_name, rule.name));
        }
    }
    for rule in &kept {
        match local.get(&rule.name) {
            None => {
                tx.insert_validation_rule(&ValidationRule {
                    id: Uuid::now_v7(),
                    object_id: object.id,
                    name: rule.name.clone(),
                    description: rule.description.clone(),
                    condition: rule.condition.clone(),
                    message: rule.message.clone(),
                    error_field: rule.error_field.clone(),
                    active: rule.active,
                    owner_plugin: None,
                    version: rule.version.max(1),
                    created_at: now,
                    created_by: Some(actor),
                    updated_at: now,
                    updated_by: Some(actor),
                })
                .await?;
            }
            Some(existing) => {
                let mut changed = existing.clone();
                changed.description = rule.description.clone();
                changed.condition = rule.condition.clone();
                changed.message = rule.message.clone();
                changed.error_field = rule.error_field.clone();
                changed.active = rule.active;
                changed.version = rule.version.max(1);
                if changed == *existing {
                    continue;
                }
                changed.updated_at = now;
                changed.updated_by = Some(actor);
                if !tx
                    .update_validation_rule(&changed, existing.version)
                    .await?
                {
                    return Err(ObjectError::VersionConflict);
                }
            }
        }
        applied
            .rules
            .push(format!("{}.{}", object.api_name, rule.name));
    }
    let described: BTreeSet<&str> = kept.iter().map(|rule| rule.name.as_str()).collect();
    for (name, rule) in &local {
        if !described.contains(name.as_str()) {
            if !tx.delete_validation_rule(rule.id, rule.version).await? {
                return Err(ObjectError::VersionConflict);
            }
            applied.rules.push(format!("{}.{name}", object.api_name));
        }
    }
    Ok(())
}

/// Makes an object's automations on the replica the server's before-save
/// `remote` ones that compile against the replica's definitions. One that
/// does not would refuse every save offline, so it stays with the server,
/// which runs it on push. Only actions that set the record's own fields are
/// kept: anything else writes elsewhere, which the server alone does.
async fn put_automations(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    remote: &[RemoteAutomation],
    actor: Uuid,
    applied: &mut DefinitionsApplied,
) -> Result<(), ObjectError> {
    let now = Utc::now();
    let local: BTreeMap<String, crate::Automation> = tx
        .automations(object.id)
        .await?
        .into_iter()
        .map(|automation| (automation.name.clone(), automation))
        .collect();
    let current = tx
        .object_by_id(object.id)
        .await?
        .ok_or(ObjectError::Invariant)?;
    let reachable = crate::rules::formula_objects(tx, &current).await?;
    let mut kept = BTreeSet::new();
    let mut runnable = Vec::new();
    for automation in remote {
        let candidate = crate::Automation {
            id: local
                .get(&automation.name)
                .map_or_else(Uuid::now_v7, |existing| existing.id),
            object_id: object.id,
            name: automation.name.clone(),
            description: automation.description.clone(),
            trigger: automation.trigger,
            timing: crate::AutomationTiming::BeforeSave,
            condition: automation.condition.clone(),
            actions: automation.actions.clone(),
            schedule: None,
            active: true,
            version: automation.version.max(1),
            created_at: now,
            created_by: Some(actor),
            updated_at: now,
            updated_by: Some(actor),
        };
        let own_fields = candidate
            .actions
            .iter()
            .all(|action| matches!(action, crate::AutomationAction::UpdateRecord { .. }));
        let targets = crate::automation::action_targets(tx, &current, &candidate.actions).await?;
        match crate::automation::compile_automation(&candidate, &current, &reachable, &targets) {
            Ok(compiled) if own_fields => runnable.push((candidate, compiled)),
            _ => applied
                .deferred_automations
                .push(format!("{}.{}", object.api_name, automation.name)),
        }
    }
    // Only those the device can run before the server runs them again,
    // without applying anything twice (`replay_safe`); the server runs
    // the rest on push.
    let compiled: Vec<&crate::automation::Compiled> =
        runnable.iter().map(|(_, compiled)| compiled).collect();
    let safe = crate::automation::replay_safe(&compiled);
    for ((candidate, _), safe) in runnable.into_iter().zip(safe) {
        let name = candidate.name.clone();
        if !safe {
            applied
                .deferred_automations
                .push(format!("{}.{name}", object.api_name));
            continue;
        }
        kept.insert(name.clone());
        match local.get(&name) {
            None => tx.insert_automation(&candidate).await?,
            Some(existing) => {
                let same = existing.description == candidate.description
                    && existing.trigger == candidate.trigger
                    && existing.timing == candidate.timing
                    && existing.condition == candidate.condition
                    && existing.actions == candidate.actions
                    && existing.active
                    && existing.version == candidate.version;
                if same {
                    continue;
                }
                let changed = crate::Automation {
                    created_at: existing.created_at,
                    created_by: existing.created_by,
                    ..candidate
                };
                if !tx.update_automation(&changed, existing.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
            }
        }
        applied
            .automations
            .push(format!("{}.{name}", object.api_name));
    }
    for (name, automation) in &local {
        if !kept.contains(name) {
            if !tx
                .delete_automation(automation.id, automation.version)
                .await?
            {
                return Err(ObjectError::VersionConflict);
            }
            applied
                .automations
                .push(format!("{}.{name}", object.api_name));
        }
    }
    Ok(())
}

/// Makes an object's quick actions on the replica the server's `remote`
/// ones that the replica can offer. An action is kept only when it would
/// pass the server's own check (`check_action`) against the object as the
/// replica defines it and, for a create action, against its child object
/// in service on the replica: its fields, presets and reference field are
/// all there. Any other is deferred: offering it would refuse every save,
/// and for a suspended plugin object would make records the server no
/// longer accepts. Running a kept action is an ordinary local create or
/// update, which the server checks again on push (ADR 0024).
async fn put_quick_actions(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    remote: &[RemoteQuickAction],
    actor: Uuid,
    applied: &mut DefinitionsApplied,
) -> Result<(), ObjectError> {
    let now = Utc::now();
    let country = crate::workspace_settings::workspace_country(tx).await?;
    let local: BTreeMap<String, QuickAction> = tx
        .quick_actions(object.id)
        .await?
        .into_iter()
        .map(|action| (action.name.clone(), action))
        .collect();
    let mut kept: BTreeMap<String, QuickAction> = BTreeMap::new();
    for action in remote {
        let target = match action.target_object.as_deref() {
            Some(name) => match tx
                .object_by_api_name(name)
                .await?
                .filter(ObjectDefinition::is_active)
            {
                Some(target) => Some(target),
                None => {
                    applied
                        .deferred_quick_actions
                        .push(format!("{}.{}", object.api_name, action.name));
                    continue;
                }
            },
            None => None,
        };
        let existing = local.get(&action.name);
        let mut candidate = QuickAction {
            id: existing.map_or_else(Uuid::now_v7, |existing| existing.id),
            object_id: object.id,
            name: action.name.clone(),
            label: action.label.clone(),
            kind: action.kind,
            position: action.position,
            target_object_id: target.as_ref().map(|target| target.id),
            target_object: target.as_ref().map(|target| target.api_name.clone()),
            target_field: action.target_field.clone(),
            fields: action.fields.clone(),
            presets: action.presets.clone(),
            offered_when: action.offered_when.clone(),
            message: action.message.clone(),
            // Kept as the server has them: a card offers only its plugin's
            // own actions, and one that confirms asks for a second press.
            owner_plugin: action.owner_plugin.clone(),
            confirm: action.confirm,
            version: action.version.max(1),
            created_at: existing.map_or(now, |existing| existing.created_at),
            created_by: existing.map_or(Some(actor), |existing| existing.created_by),
            updated_at: now,
            updated_by: Some(actor),
        };
        let usable = (candidate.kind == QuickActionKind::Create) == target.is_some()
            && crate::quick_actions::check_action(&mut candidate, object, target.as_ref(), country)
                .is_empty();
        if usable {
            kept.insert(candidate.name.clone(), candidate);
        } else {
            applied
                .deferred_quick_actions
                .push(format!("{}.{}", object.api_name, action.name));
        }
    }
    // Removals first, so a name the server reused for a different kind or
    // child object is free again.
    for (name, existing) in &local {
        let replaced = kept
            .get(name)
            .is_some_and(|action| !same_shape(existing, action));
        if kept.contains_key(name) && !replaced {
            continue;
        }
        if !tx
            .delete_quick_action(existing.id, existing.version)
            .await?
        {
            return Err(ObjectError::VersionConflict);
        }
        if !replaced {
            applied
                .quick_actions
                .push(format!("{}.{name}", object.api_name));
        }
    }
    for (name, action) in &kept {
        match local.get(name) {
            Some(existing) if same_shape(existing, action) => {
                let unchanged = existing.label == action.label
                    && existing.position == action.position
                    && existing.fields == action.fields
                    && existing.presets == action.presets
                    && existing.offered_when == action.offered_when
                    && existing.confirm == action.confirm
                    && existing.message == action.message
                    && existing.version == action.version;
                if unchanged {
                    continue;
                }
                if !tx.update_quick_action(action, existing.version).await? {
                    return Err(ObjectError::VersionConflict);
                }
            }
            Some(_) => {
                let mut fresh = action.clone();
                fresh.id = Uuid::now_v7();
                fresh.created_at = now;
                fresh.created_by = Some(actor);
                tx.insert_quick_action(&fresh).await?;
            }
            None => tx.insert_quick_action(action).await?,
        }
        applied
            .quick_actions
            .push(format!("{}.{name}", object.api_name));
    }
    Ok(())
}

/// Whether two actions of one name are the same action: what the server
/// never changes after creating one (its kind, child object and reference
/// field) is the same.
/// Whether a local action can be updated in place to the server's. One a
/// replica took before it kept the declaring plugin (`owner_plugin: None`)
/// is made again, so a card finds its plugin's own action.
fn same_shape(local: &QuickAction, remote: &QuickAction) -> bool {
    local.kind == remote.kind
        && local.target_object_id == remote.target_object_id
        && local.target_field == remote.target_field
        && local.owner_plugin == remote.owner_plugin
}

async fn put_assistant_settings(
    tx: &mut dyn ObjectTx,
    remote: RemoteAssistantSettings,
    actor: Uuid,
    applied: &mut DefinitionsApplied,
) -> Result<(), ObjectError> {
    let local = tx.assistant_settings().await?.unwrap_or_default();
    if local.enabled == remote.enabled && local.version == remote.version.max(1) {
        return Ok(());
    }
    if !local.enabled && !remote.enabled && local.version == 0 {
        return Ok(());
    }
    let settings = crate::AssistantSettings {
        enabled: remote.enabled,
        version: remote.version.max(1),
        updated_at: Some(Utc::now()),
        updated_by: Some(actor),
    };
    if !tx.put_assistant_settings(&settings, local.version).await? {
        return Err(ObjectError::VersionConflict);
    }
    applied.assistant_policy.push("workspace".to_owned());
    Ok(())
}

/// Makes an object's assistant policy on the replica the server's, by the
/// replica's own field and quick action ids.
async fn put_assistant_policy(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    remote: &RemoteAssistantPolicy,
    actor: Uuid,
    applied: &mut DefinitionsApplied,
) -> Result<(), ObjectError> {
    let local = crate::assistant_policy::stored_policy(tx, object.id).await?;
    let actions = tx.quick_actions(object.id).await?;
    let exposed = remote.exposed;
    let mut next = crate::StoredAssistantPolicy {
        object_id: object.id,
        exposed,
        writable: exposed && remote.writable,
        indexable: exposed && remote.indexable,
        exclude_name: remote.excluded_fields.iter().any(|name| name == "name"),
        excluded_field_ids: remote
            .excluded_fields
            .iter()
            .filter_map(|name| object.field(name).map(|field| field.id))
            .collect(),
        offered_action_ids: if exposed {
            remote
                .offered_actions
                .iter()
                .filter_map(|name| actions.iter().find(|action| action.name == *name))
                .map(|action| action.id)
                .take(crate::assistant_policy::OFFERED_ACTIONS_MAX)
                .collect()
        } else {
            Vec::new()
        },
        version: remote.version.max(1),
        updated_at: local.updated_at,
        updated_by: local.updated_by,
    };
    let unchanged = local.version > 0
        && local.exposed == next.exposed
        && local.writable == next.writable
        && local.indexable == next.indexable
        && local.exclude_name == next.exclude_name
        && local.excluded_field_ids == next.excluded_field_ids
        && local.offered_action_ids == next.offered_action_ids
        && local.version == next.version;
    let off = next
        == crate::StoredAssistantPolicy {
            version: next.version,
            updated_at: next.updated_at,
            updated_by: next.updated_by,
            ..crate::StoredAssistantPolicy::off(object.id)
        };
    if unchanged || (local.version == 0 && off) {
        return Ok(());
    }
    next.updated_at = Utc::now();
    next.updated_by = Some(actor);
    if !tx.put_assistant_policy(&next, local.version).await? {
        return Err(ObjectError::VersionConflict);
    }
    applied.assistant_policy.push(object.api_name.clone());
    Ok(())
}
