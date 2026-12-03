//! Contacts' custom fields as engine fields (ADR 0035 §2). What a
//! definition becomes is Contacts' own mapping
//! ([`contacts_plugin::field_plan`]), shared with the v1 definition routes;
//! this module moves records' values under the fields' names.

use contacts_plugin::ContactCustomFieldTarget;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub use contacts_plugin::field_plan::{engine_name, plan, FieldPlan, ValueStats};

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
    use contacts_plugin::{
        ContactCustomFieldDefinition, ContactCustomFieldType, DataClassification,
    };
    use platform_objects::FieldType;
    use serde_json::json;
    use uuid::Uuid;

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
