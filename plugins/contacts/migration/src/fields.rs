//! Contacts' custom fields as engine fields (ADR 0035 §2): each definition
//! becomes a workspace field `custom:<name>` (the `__c` suffix dropped) on
//! the matching object, keeping its id, label, description, required,
//! unique, indexed, options and governance. Limits a field cannot hold
//! become validation rules. A disabled or archived definition, whose values
//! Contacts shows but no longer lets anyone change, becomes a read-only
//! field.

use contacts_plugin::{
    ContactCustomFieldDefinition, ContactCustomFieldTarget, ContactCustomFieldType,
    DataClassification,
};
use platform_objects::{
    CreateField, CreateValidationRule, DataClassification as EngineClassification, FieldGovernance,
    FieldType, PicklistOption,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

/// The longest value a text field keeps; longer text becomes long text.
const TEXT_LIMIT: usize = 255;
/// The most decimal places a number keeps (the engine's scale limit).
const SCALE_LIMIT: u32 = 8;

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
        lookup_filter: None,
        formula: None,
        formula_type: None,
        rollup: None,
        read_permission: None,
        write_permission: None,
        governance: FieldGovernance {
            data_classification: Some(match definition.data_classification {
                DataClassification::Public => EngineClassification::Public,
                DataClassification::Internal => EngineClassification::Internal,
                DataClassification::Personal => EngineClassification::Personal,
                DataClassification::Sensitive => EngineClassification::Sensitive,
            }),
            purpose: definition.purpose.clone(),
            retention_days: definition
                .retention_days
                .map(|days| i32::try_from(days).unwrap_or(i32::MAX)),
            encrypted: definition.encrypted,
        },
        read_only: !active,
        // What the field cannot hold: the v1 type, the schema as v1 took
        // it, and whether a read-only field was disabled or archived.
        plugin_settings: contacts_plugin::engine::V1FieldSettings::of(definition).document(),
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

/// Which object a definition's field goes on.
pub fn object_for(target: ContactCustomFieldTarget) -> &'static str {
    match target {
        ContactCustomFieldTarget::Person => crate::PERSON,
        ContactCustomFieldTarget::Organisation => crate::ORGANISATION,
    }
}

/// A value the move changes as the engine would store it: Contacts keeps
/// text as it was typed, the engine trims it and leaves out blank text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The engine field.
    pub field: String,
    pub change: &'static str,
}

/// Surrounding white space removed.
pub const TRIMMED: &str = "surrounding spaces removed";
/// Only white space, so left out.
pub const BLANK: &str = "blank, left out";

/// Puts `value` under `field` as the engine stores it, and notes any change.
fn put(values: &mut Map<String, Value>, changes: &mut Vec<Change>, field: String, value: Value) {
    match value {
        Value::Null => {}
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                changes.push(Change {
                    field,
                    change: BLANK,
                });
            } else {
                if trimmed.len() != text.len() {
                    changes.push(Change {
                        field: field.clone(),
                        change: TRIMMED,
                    });
                }
                values.insert(field, Value::String(trimmed.to_owned()));
            }
        }
        other => {
            values.insert(field, other);
        }
    }
}

/// Adds a record's custom field values, under their engine names, and the
/// values other plugins keep on it, under their extension fields'
/// (`example.loyalty:tier`, ADR 0035 G6), each as the engine stores it, so
/// a record's checksum is that of what the engine keeps. A key with no
/// definition keeps its Contacts name, so the engine refuses it rather
/// than losing it. Answers the values it changed.
pub fn add_values(
    values: &mut Map<String, Value>,
    custom: &BTreeMap<String, Value>,
    extensions: &BTreeMap<String, BTreeMap<String, Value>>,
    plans: &BTreeMap<String, &FieldPlan>,
) -> Vec<Change> {
    let mut changes = Vec::new();
    for (key, value) in custom {
        match plans.get(key) {
            Some(plan) if plan.json && !value.is_null() => {
                put(
                    values,
                    &mut changes,
                    plan.field.clone(),
                    Value::String(value.to_string()),
                );
            }
            Some(plan) => put(values, &mut changes, plan.field.clone(), value.clone()),
            None => put(values, &mut changes, key.clone(), value.clone()),
        }
    }
    for (plugin, fields) in extensions {
        for (key, value) in fields {
            put(
                values,
                &mut changes,
                format!("{plugin}:{key}"),
                value.clone(),
            );
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;

    fn definition(
        api_name: &str,
        field_type: ContactCustomFieldType,
        schema: Value,
    ) -> ContactCustomFieldDefinition {
        ContactCustomFieldDefinition {
            id: Uuid::now_v7(),
            tenant_id: Uuid::now_v7(),
            applies_to: ContactCustomFieldTarget::Person,
            api_name: api_name.into(),
            label: "Badge".into(),
            description: None,
            field_type,
            required: true,
            unique_per_tenant: false,
            indexed: false,
            options: vec!["gold".into(), "silver".into()],
            validation_schema: schema,
            data_classification: DataClassification::Internal,
            purpose: Some("Access".into()),
            retention_days: None,
            encrypted: false,
            version: 1,
            disabled_at: None,
            archived_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn text_grows_into_long_text_when_its_values_do() {
        let text = definition("badge__c", ContactCustomFieldType::Text, json!({}));
        let short = plan(
            crate::PERSON,
            &text,
            ValueStats {
                max_chars: 40,
                max_decimals: 0,
            },
        );
        assert_eq!(
            (short.field.as_str(), short.input.field_type),
            ("custom:badge", FieldType::Text)
        );
        assert_eq!(short.id, text.id);
        let long = plan(
            crate::PERSON,
            &text,
            ValueStats {
                max_chars: 300,
                max_decimals: 0,
            },
        );
        assert_eq!(long.input.field_type, FieldType::LongText);
    }

    #[test]
    fn limits_become_field_lengths_or_rules() {
        let text = definition(
            "badge__c",
            ContactCustomFieldType::Text,
            json!({"min_length": 3, "max_length": 12}),
        );
        let planned = plan(crate::PERSON, &text, ValueStats::default());
        assert_eq!(planned.input.max_length, Some(12));
        assert_eq!(
            planned
                .rules
                .iter()
                .map(|rule| rule.name.as_str())
                .collect::<Vec<_>>(),
            vec!["badge_min_length"]
        );
        let phone = definition(
            "desk__c",
            ContactCustomFieldType::Phone,
            json!({"max_length": 20}),
        );
        assert_eq!(
            plan(crate::PERSON, &phone, ValueStats::default())
                .rules
                .iter()
                .map(|rule| rule.condition.as_str())
                .collect::<Vec<_>>(),
            vec!["LEN(custom:desk) > 20"],
            "a phone field holds no length, so a rule does"
        );
        let number = definition(
            "score__c",
            ContactCustomFieldType::Number,
            json!({"minimum": 0, "maximum": 10}),
        );
        let planned = plan(
            crate::PERSON,
            &number,
            ValueStats {
                max_chars: 0,
                max_decimals: 2,
            },
        );
        assert_eq!(planned.input.scale, Some(2), "scale from the data");
        assert_eq!(planned.rules.len(), 2);
    }

    #[test]
    fn inactive_definitions_become_read_only_fields_without_rules() {
        let mut text = definition(
            "badge__c",
            ContactCustomFieldType::Text,
            json!({"min_length": 3}),
        );
        text.disabled_at = Some(Utc::now());
        let planned = plan(crate::PERSON, &text, ValueStats::default());
        assert!(planned.input.read_only);
        assert!(!planned.input.required);
        assert!(planned.rules.is_empty());
    }

    #[test]
    fn values_move_under_their_engine_names() {
        let json_definition = definition("profile__c", ContactCustomFieldType::Json, json!({}));
        let badge = definition("badge__c", ContactCustomFieldType::Text, json!({}));
        let plans = [
            plan(crate::PERSON, &json_definition, ValueStats::default()),
            plan(crate::PERSON, &badge, ValueStats::default()),
        ];
        let by_name: BTreeMap<String, &FieldPlan> = plans
            .iter()
            .map(|plan| (plan.definition.clone(), plan))
            .collect();
        let mut values = Map::new();
        let changes = add_values(
            &mut values,
            &BTreeMap::from([
                ("badge__c".to_owned(), json!("B-1")),
                ("profile__c".to_owned(), json!({"a": 1})),
                ("gone__c".to_owned(), Value::Null),
                ("note__c".to_owned(), json!("  spaced ")),
                ("blank__c".to_owned(), json!("   ")),
            ]),
            &BTreeMap::from([(
                "example.loyalty".to_owned(),
                BTreeMap::from([("tier".to_owned(), json!("gold"))]),
            )]),
            &by_name,
        );
        assert_eq!(
            Value::Object(values),
            json!({
                "custom:badge": "B-1",
                "custom:profile": "{\"a\":1}",
                "note__c": "spaced",
                "example.loyalty:tier": "gold",
            })
        );
        assert_eq!(
            changes,
            vec![
                Change {
                    field: "blank__c".into(),
                    change: BLANK
                },
                Change {
                    field: "note__c".into(),
                    change: TRIMMED
                },
            ],
            "trimmed as the engine stores text, and reported"
        );
    }

    #[test]
    fn decimals_are_counted_from_the_value() {
        let mut stats = ValueStats::default();
        stats.add(&json!(1.25));
        stats.add(&json!(3));
        assert_eq!(stats.max_decimals, 2);
    }
}
