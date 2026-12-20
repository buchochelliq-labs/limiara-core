//! A v1 custom field definition as an engine field (ADR 0035 §2): each
//! definition becomes a workspace field `custom:<name>` (the `__c` suffix
//! dropped) on the matching object, keeping its label, description,
//! required, unique, indexed, options and governance, with what the field
//! cannot hold in its plugin settings. Limits a field cannot hold become
//! validation rules that guard it. A disabled or archived definition,
//! whose values Contacts shows but no longer lets anyone change, becomes a
//! read-only field without rules. Used by the migration and by the v1
//! definition routes once a workspace is on the engine.

use crate::{ContactCustomFieldDefinition, ContactCustomFieldType, DataClassification};
use platform_objects::{
    CreateField, CreateValidationRule, DataClassification as EngineClassification, FieldGovernance,
    FieldType, PicklistOption,
};
use serde_json::Value;
use uuid::Uuid;

/// The longest value a text field keeps; longer text becomes long text.
pub const TEXT_LIMIT: usize = 255;
/// The most decimal places a number keeps (the engine's scale limit).
pub const SCALE_LIMIT: u32 = 8;

/// What the data says about one definition's values, so the field can
/// hold them all: the longest text, and the most decimal places.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ValueStats {
    pub max_chars: usize,
    pub max_decimals: u32,
}

impl ValueStats {
    pub fn add(&mut self, value: &Value) {
        match value {
            Value::String(text) => self.max_chars = self.max_chars.max(text.chars().count()),
            Value::Number(number) => self.max_decimals = self.max_decimals.max(decimals(number)),
            _ => {}
        }
    }
}

fn decimals(number: &serde_json::Number) -> u32 {
    let text = number.to_string();
    if text.contains(['e', 'E']) {
        // An exponent: more places than any field keeps.
        return SCALE_LIMIT + 1;
    }
    text.split_once('.')
        .map_or(0, |(_, fraction)| fraction.len() as u32)
}

/// What one Contacts definition becomes.
#[derive(Debug, Clone)]
pub struct FieldPlan {
    /// The engine object it goes on.
    pub object: &'static str,
    /// The Contacts name, `badge_number__c`.
    pub definition: String,
    /// The engine field, `custom:badge_number`.
    pub field: String,
    pub id: Uuid,
    pub input: CreateField,
    pub rules: Vec<CreateValidationRule>,
    /// Values are JSON documents, kept as their text.
    pub json: bool,
}

/// `badge_number__c` → `badge_number`.
pub fn engine_name(api_name: &str) -> &str {
    api_name.strip_suffix("__c").unwrap_or(api_name)
}

fn limit(schema: &Value, key: &str) -> Option<f64> {
    schema.get(key).and_then(Value::as_f64)
}

/// The engine field and rules for `definition`, sized for its values.
pub fn plan(
    object: &'static str,
    definition: &ContactCustomFieldDefinition,
    stats: ValueStats,
) -> FieldPlan {
    let name = engine_name(&definition.api_name).to_owned();
    let field = format!("custom:{name}");
    let schema = &definition.validation_schema;
    let max_length = limit(schema, "max_length");
    let mut length_on_field = false;
    let (field_type, max) = match definition.field_type {
        ContactCustomFieldType::Text => {
            let declared = max_length.map(|max| max as usize);
            if stats.max_chars > TEXT_LIMIT || declared.is_some_and(|max| max > TEXT_LIMIT) {
                length_on_field = declared.is_some();
                ("long_text", declared)
            } else {
                length_on_field = declared.is_some();
                ("text", declared)
            }
        }
        ContactCustomFieldType::Textarea => {
            length_on_field = max_length.is_some();
            ("long_text", max_length.map(|max| max as usize))
        }
        ContactCustomFieldType::Email => {
            length_on_field = max_length.is_some();
            ("email", max_length.map(|max| max as usize))
        }
        ContactCustomFieldType::Phone => ("phone", None),
        ContactCustomFieldType::Number => ("number", None),
        ContactCustomFieldType::Boolean => ("boolean", None),
        ContactCustomFieldType::Date => ("date", None),
        ContactCustomFieldType::DateTime => ("date_time", None),
        ContactCustomFieldType::Select => ("picklist", None),
        ContactCustomFieldType::MultiSelect => ("multi_picklist", None),
        ContactCustomFieldType::Json => ("long_text", None),
    };
    let active = definition.is_active();
    let field_type = match field_type {
        "long_text" => FieldType::LongText,
        "email" => FieldType::Email,
        "phone" => FieldType::Phone,
        "number" => FieldType::Number,
        "boolean" => FieldType::Boolean,
        "date" => FieldType::Date,
        "date_time" => FieldType::DateTime,
        "picklist" => FieldType::Picklist,
        "multi_picklist" => FieldType::MultiPicklist,
        _ => FieldType::Text,
    };
    let input = CreateField {
        name: name.clone(),
        label: definition.label.clone(),
        field_type,
        description: definition.description.clone(),
        // A read-only field takes no new values, so nothing is required.
        required: definition.required && active,
        unique: definition.unique_per_tenant,
        indexed: definition.indexed,
        searchable: false,
        track_history: false,
        max_length: max.map(|max| i32::try_from(max).unwrap_or(i32::MAX)),
        scale: (field_type == FieldType::Number)
            .then(|| stats.max_decimals.min(SCALE_LIMIT) as i32),
        options: if matches!(field_type, FieldType::Picklist | FieldType::MultiPicklist) {
            definition
                .options
                .iter()
                .map(|option| PicklistOption {
                    value: option.clone(),
                    label: option.clone(),
                    active: true,
                    default: false,
                    workspace: false,
                    outcome: Default::default(),
                    weight: None,
                })
                .collect()
        } else {
            Vec::new()
        },
        default_value: None,
        reference_object: None,
        reference_objects: None,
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
        governance: FieldGovernance {
            data_classification: match (definition.data_classification, &definition.purpose) {
                // Contacts states a purpose for every field that is not
                // public. An internal one without is an engine field that
                // stated no classification, as v1 reads it
                // (`definition_from_field`): it goes back stating none.
                (DataClassification::Internal, None) => None,
                (DataClassification::Public, _) => Some(EngineClassification::Public),
                (DataClassification::Internal, Some(_)) => Some(EngineClassification::Internal),
                (DataClassification::Personal, _) => Some(EngineClassification::Personal),
                (DataClassification::Sensitive, _) => Some(EngineClassification::Sensitive),
            },
            purpose: definition.purpose.clone(),
            retention_days: definition
                .retention_days
                .map(|days| i32::try_from(days).unwrap_or(i32::MAX)),
            encrypted: definition.encrypted,
        },
        read_only: !active,
        // What the field cannot hold: the v1 type, the schema as v1 took
        // it, and whether a read-only field was disabled or archived.
        plugin_settings: crate::engine::V1FieldSettings::of(definition).document(),
    };

    // Limits the field cannot hold become rules; a read-only field takes no
    // new values, so it needs none.
    let mut rules = Vec::new();
    if active {
        let mut rule = |suffix: &str, condition: String, message: String| {
            rules.push(CreateValidationRule {
                name: format!("{name}_{suffix}"),
                description: Some(format!("Moved from Contacts' {}", definition.api_name)),
                condition,
                message,
                error_field: Some(field.clone()),
                active: Some(true),
            });
        };
        if let Some(min) = limit(schema, "min_length") {
            rule(
                "min_length",
                format!("AND(NOT(ISBLANK({field})), LEN({field}) < {min})"),
                format!("{} has at least {min} characters.", definition.label),
            );
        }
        if let (Some(max), false) = (max_length, length_on_field) {
            rule(
                "max_length",
                format!("LEN({field}) > {max}"),
                format!("{} has at most {max} characters.", definition.label),
            );
        }
        if let Some(min) = limit(schema, "minimum") {
            rule(
                "minimum",
                format!("AND(NOT(ISBLANK({field})), {field} < {min})"),
                format!("{} is at least {min}.", definition.label),
            );
        }
        if let Some(max) = limit(schema, "maximum") {
            rule(
                "maximum",
                format!("AND(NOT(ISBLANK({field})), {field} > {max})"),
                format!("{} is at most {max}.", definition.label),
            );
        }
    }
    FieldPlan {
        object,
        definition: definition.api_name.clone(),
        field,
        id: definition.id,
        input,
        rules,
        json: definition.field_type == ContactCustomFieldType::Json,
    }
}
