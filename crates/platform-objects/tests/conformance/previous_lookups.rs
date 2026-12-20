//! An `update_related` action that reaches the record a lookup pointed to
//! before the change (ADR 0045 E8), on every backend.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

fn automation(value: Value) -> CreateAutomation {
    serde_json::from_value(value).expect("automation")
}

fn codes(error: ObjectError) -> Vec<(String, &'static str)> {
    match error {
        ObjectError::Validation(issues) => issues
            .into_iter()
            .map(|issue| (issue.field, issue.code))
            .collect(),
        other => panic!("expected validation issues, got {other:?}"),
    }
}

async fn relation(admin: &ObjectService, account: &Record) -> Value {
    admin
        .get_record("custom:account", &account.public_id, false)
        .await
        .expect("account")
        .values
        .get("custom:relation")
        .cloned()
        .unwrap_or(Value::Null)
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    admin
        .create_object(object("account", "Account"), context())
        .await
        .expect("account");
    admin
        .create_field(
            "custom:account",
            field("relation", FieldType::Text),
            context(),
        )
        .await
        .expect("relation");
    admin
        .create_object(object("contact", "Contact"), context())
        .await
        .expect("contact");
    let mut lookup = field("account", FieldType::Lookup);
    lookup.reference_object = Some("custom:account".into());
    admin
        .create_field("custom:contact", lookup, context())
        .await
        .expect("lookup");

    // Only an after-save automation sees the record as it was.
    for timing in ["async", "before_save"] {
        let error = admin
            .create_automation(
                "custom:contact",
                automation(json!({
                    "name": "early", "trigger": "update", "timing": timing,
                    "actions": [{"type": "update_related", "lookup": "custom:account",
                                 "previous": true, "values": [
                        {"field": "custom:relation", "formula": "'indirect'"}]}]})),
                context(),
            )
            .await
            .expect_err("previous outside after save");
        assert!(
            codes(error).contains(&(
                "actions[0].previous".into(),
                "automations.previous_not_allowed"
            )),
            "{timing}"
        );
    }

    // The new account is direct, the one before it indirect.
    let created = admin
        .create_automation(
            "custom:contact",
            automation(json!({
                "name": "direct", "trigger": "create_or_update", "timing": "after_save",
                "actions": [
                    {"type": "update_related", "lookup": "custom:account", "values": [
                        {"field": "custom:relation", "formula": "'direct'"}]},
                    {"type": "update_related", "lookup": "custom:account", "previous": true,
                     "values": [{"field": "custom:relation", "formula": "'indirect'"}]}]})),
            context(),
        )
        .await
        .expect("direct");
    assert!(matches!(
        created.actions[1],
        AutomationAction::UpdateRelated { previous: true, .. }
    ));
    assert!(matches!(
        created.actions[0],
        AutomationAction::UpdateRelated {
            previous: false,
            ..
        }
    ));
    let wire = serde_json::to_value(&created.actions).expect("actions");
    assert_eq!(wire[1]["previous"], json!(true));
    assert!(wire[0].get("previous").is_none(), "left out when false");

    let first = admin
        .create_record("custom:account", &body(json!({"name": "First"})), context())
        .await
        .expect("first");
    let second = admin
        .create_record(
            "custom:account",
            &body(json!({"name": "Second"})),
            context(),
        )
        .await
        .expect("second");

    // A create has no previous value.
    let ana = admin
        .create_record(
            "custom:contact",
            &body(json!({"name": "Ana", "custom:account": first.public_id})),
            context(),
        )
        .await
        .expect("ana");
    assert_eq!(relation(&admin, &first).await, json!("direct"));
    assert_eq!(relation(&admin, &second).await, Value::Null);

    // A change that leaves the lookup alone does not reach it as previous.
    let ana = admin
        .update_record(
            "custom:contact",
            &ana.public_id,
            ana.version,
            &body(json!({"name": "Ana Silva"})),
            context(),
        )
        .await
        .expect("rename");
    assert_eq!(relation(&admin, &first).await, json!("direct"));

    // Moving the contact: the new account is direct, the old one indirect.
    let ana = admin
        .update_record(
            "custom:contact",
            &ana.public_id,
            ana.version,
            &body(json!({"custom:account": second.public_id})),
            context(),
        )
        .await
        .expect("move");
    assert_eq!(relation(&admin, &first).await, json!("indirect"));
    assert_eq!(relation(&admin, &second).await, json!("direct"));

    // Clearing it reaches the previous account too.
    admin
        .update_record(
            "custom:contact",
            &ana.public_id,
            ana.version,
            &body(json!({"custom:account": null})),
            context(),
        )
        .await
        .expect("clear");
    assert_eq!(relation(&admin, &second).await, json!("indirect"));
}
