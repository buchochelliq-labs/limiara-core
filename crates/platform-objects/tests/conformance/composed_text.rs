//! A `compose_text` action that sets a text field from two fields of
//! related records (ADR 0045 E10), on every backend: a household named
//! after its current members, "Ana & João Silva".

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

/// The household's name from its members, set on the household a
/// membership points to (or pointed to, with `previous`).
fn compose(overrides: Value) -> Value {
    let mut action = json!({
        "type": "compose_text",
        "lookup": "custom:household",
        "field": "name",
        "only_while": "custom:follows",
        "related_object": "custom:member",
        "related_lookup": "custom:household",
        "filter": "custom:current = true",
        "order_by": "created_at",
        "first": "custom:contact.custom:first",
        "shared": "custom:contact.custom:last",
    });
    for (key, value) in overrides.as_object().expect("overrides") {
        if value.is_null() {
            action.as_object_mut().expect("action").remove(key);
        } else {
            action[key] = value.clone();
        }
    }
    action
}

async fn name(admin: &ObjectService, household: &Record) -> String {
    admin
        .get_record("custom:household", &household.public_id, false)
        .await
        .expect("household")
        .name
}

async fn refused(
    admin: &ObjectService,
    timing: &str,
    action: Value,
) -> Vec<(String, &'static str)> {
    let error = admin
        .create_automation(
            "custom:member",
            automation(json!({
                "name": "refused", "trigger": "create_or_update", "timing": timing,
                "actions": [action]})),
            context(),
        )
        .await
        .expect_err("refused");
    codes(error)
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    admin
        .create_object(object("household", "Household"), context())
        .await
        .expect("household");
    admin
        .create_field(
            "custom:household",
            field("follows", FieldType::Boolean),
            context(),
        )
        .await
        .expect("follows");
    // Contacts are private: members see only their own.
    let mut contact = object("contact", "Contact");
    contact.sharing_model = Some(SharingModel::Private);
    admin
        .create_object(contact, context())
        .await
        .expect("contact");
    for name in ["first", "last"] {
        admin
            .create_field("custom:contact", field(name, FieldType::Text), context())
            .await
            .expect("name field");
    }
    admin
        .create_field("custom:contact", field("notes", FieldType::Text), context())
        .await
        .expect("notes");
    let mut household = field("household", FieldType::Lookup);
    household.reference_object = Some("custom:household".into());
    admin
        .create_field("custom:contact", household.clone(), context())
        .await
        .expect("contact's household");
    admin
        .create_object(object("member", "Member"), context())
        .await
        .expect("member");
    admin
        .create_field("custom:member", household, context())
        .await
        .expect("member's household");
    let mut person = field("contact", FieldType::Lookup);
    person.reference_object = Some("custom:contact".into());
    admin
        .create_field("custom:member", person, context())
        .await
        .expect("member's contact");
    let mut current = field("current", FieldType::Boolean);
    current.indexed = true;
    admin
        .create_field("custom:member", current, context())
        .await
        .expect("current");

    // What the action names is checked when it is saved.
    let cases = [
        // After saving, the record itself is not set.
        (
            "after_save",
            compose(json!({"lookup": null})),
            "actions",
            "automations.actions_invalid",
        ),
        (
            "async",
            compose(json!({"previous": true})),
            "actions[0].previous",
            "automations.previous_not_allowed",
        ),
        (
            "after_save",
            compose(json!({"lookup": "custom:current"})),
            "actions[0].lookup",
            "automations.lookup_invalid",
        ),
        (
            "after_save",
            compose(json!({"field": "custom:follows"})),
            "actions[0].field",
            "automations.field_invalid",
        ),
        (
            "after_save",
            compose(json!({"only_while": "name"})),
            "actions[0].only_while",
            "automations.field_invalid",
        ),
        // Names only: nothing that changes the query's shape.
        (
            "after_save",
            compose(json!({"first": "custom:contact.custom:first, name"})),
            "actions[0].first",
            "automations.compose_invalid",
        ),
        (
            "after_save",
            compose(json!({"order_by": "created_at DESC"})),
            "actions[0].order_by",
            "automations.compose_invalid",
        ),
        (
            "after_save",
            compose(json!({"filter": "custom:current = true) OR (custom:current = false"})),
            "actions[0].filter",
            "automations.compose_invalid",
        ),
        (
            "after_save",
            compose(json!({"filter": "custom:current = true ORDER BY name"})),
            "actions[0].filter",
            "automations.compose_invalid",
        ),
        (
            "after_save",
            compose(json!({"shared": "custom:contact.custom:first"})),
            "actions[0].shared",
            "automations.compose_invalid",
        ),
        (
            "after_save",
            compose(json!({"related_object": "custom:nothing"})),
            "actions[0].related_object",
            "automations.object_unknown",
        ),
        // The lookup back must point at the record being set.
        (
            "after_save",
            compose(json!({"related_lookup": "custom:contact"})),
            "actions[0].related_lookup",
            "automations.lookup_invalid",
        ),
        // The query must run: ordering takes an indexed field, and the
        // text comes from text fields.
        (
            "after_save",
            compose(json!({"order_by": "custom:contact.custom:first"})),
            "actions[0]",
            "automations.compose_invalid",
        ),
        (
            "after_save",
            compose(json!({"first": "custom:current"})),
            "actions[0].first",
            "automations.compose_invalid",
        ),
    ];
    for (timing, action, at, code) in cases {
        let found = refused(&admin, timing, action.clone()).await;
        assert!(
            found.contains(&(at.to_owned(), code)),
            "{action}: {found:?}"
        );
    }

    // A member who customises an object without managing objects cannot
    // give it one: it reads other records as the system.
    let customising = Uuid::now_v7();
    admin
        .set_object_permission(
            "custom:member",
            customising,
            AccessFlags {
                read: true,
                customise: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant customise");
    let customiser = service(&store, caller(tenant, Uuid::now_v7(), &[], &[customising]));
    let error = customiser
        .create_automation(
            "custom:member",
            automation(json!({
                "name": "household_name", "trigger": "create_or_update",
                "timing": "after_save", "actions": [compose(json!({}))]})),
            context(),
        )
        .await
        .expect_err("customiser");
    assert!(matches!(error, ObjectError::PermissionDenied), "{error:?}");

    // A membership names its household, now and before it moved; a
    // removed or restored one too; a contact's new name reaches the
    // household it lives in; turning naming back on names it at once.
    for (name, trigger) in [
        ("household_name", "create_or_update"),
        ("household_name_removed", "delete"),
        ("household_name_restored", "undelete"),
    ] {
        let created = admin
            .create_automation(
                "custom:member",
                automation(json!({
                    "name": name, "trigger": trigger, "timing": "after_save",
                    "actions": [compose(json!({})), compose(json!({"previous": true}))]})),
                context(),
            )
            .await
            .expect("membership automation");
        let wire = serde_json::to_value(&created.actions).expect("actions");
        assert_eq!(wire[0]["type"], json!("compose_text"));
        assert!(wire[0].get("previous").is_none(), "left out when false");
        assert!(wire[0].get("values").is_none(), "no formulas");
    }
    admin
        .create_automation(
            "custom:contact",
            automation(json!({
                "name": "household_name", "trigger": "update", "timing": "after_save",
                "condition": "ISCHANGED(custom:first) || ISCHANGED(custom:last)",
                "actions": [compose(json!({}))]})),
            context(),
        )
        .await
        .expect("contact automation");
    admin
        .create_automation(
            "custom:household",
            automation(json!({
                "name": "household_name", "trigger": "update", "timing": "before_save",
                "condition": "ISCHANGED(custom:follows)",
                "actions": [compose(json!({"lookup": null}))]})),
            context(),
        )
        .await
        .expect("household automation");

    let silva = admin
        .create_record(
            "custom:household",
            &body(json!({"name": "New household", "custom:follows": true})),
            context(),
        )
        .await
        .expect("silva");
    let contact = |first: &str, last: &str| {
        body(
            json!({"name": if first.is_empty() { "Occupant".to_owned() } else { format!("{first} {last}") },
                    "custom:first": first, "custom:last": last,
                    "custom:household": silva.public_id}),
        )
    };
    let mut contacts = Vec::new();
    for (first, last) in [
        ("Ana", "Silva"),
        ("João", "Silva"),
        ("Rita", "Costa"),
        ("", ""),
    ] {
        contacts.push(
            admin
                .create_record("custom:contact", &contact(first, last), context())
                .await
                .expect("contact"),
        );
    }
    let join = |household: &Record, person: &Record| {
        body(
            json!({"name": "Member", "custom:household": household.public_id,
                    "custom:contact": person.public_id, "custom:current": true}),
        )
    };

    // Nobody yet: the name stays as it was.
    assert_eq!(name(&admin, &silva).await, "New household");
    admin
        .create_record("custom:member", &join(&silva, &contacts[0]), context())
        .await
        .expect("ana joins");
    assert_eq!(name(&admin, &silva).await, "Ana Silva");
    let joao = admin
        .create_record("custom:member", &join(&silva, &contacts[1]), context())
        .await
        .expect("joão joins");
    assert_eq!(name(&admin, &silva).await, "Ana & João Silva");
    let rita = admin
        .create_record("custom:member", &join(&silva, &contacts[2]), context())
        .await
        .expect("rita joins");
    assert_eq!(name(&admin, &silva).await, "Ana & João Silva & Rita Costa");
    // A member whose name is not known is left out.
    admin
        .create_record("custom:member", &join(&silva, &contacts[3]), context())
        .await
        .expect("unknown joins");
    assert_eq!(name(&admin, &silva).await, "Ana & João Silva & Rita Costa");

    // A membership that ends leaves the name; one removed too, and
    // restoring it brings it back.
    let rita = admin
        .update_record(
            "custom:member",
            &rita.public_id,
            rita.version,
            &body(json!({"custom:current": false})),
            context(),
        )
        .await
        .expect("rita leaves");
    assert_eq!(name(&admin, &silva).await, "Ana & João Silva");
    let joao = admin
        .delete_record("custom:member", &joao.public_id, joao.version, context())
        .await
        .expect("joão removed");
    assert_eq!(name(&admin, &silva).await, "Ana Silva");
    admin
        .undelete_record("custom:member", &joao.public_id, joao.version, context())
        .await
        .expect("joão restored");
    assert_eq!(name(&admin, &silva).await, "Ana & João Silva");

    // A member's new name reaches the household.
    admin
        .update_record(
            "custom:contact",
            &contacts[0].public_id,
            contacts[0].version,
            &body(json!({"custom:last": "Sousa"})),
            context(),
        )
        .await
        .expect("ana renamed");
    assert_eq!(name(&admin, &silva).await, "Ana Sousa & João Silva");

    // Renamed by hand, with naming turned off: it stays.
    let current = admin
        .get_record("custom:household", &silva.public_id, false)
        .await
        .expect("silva");
    let current = admin
        .update_record(
            "custom:household",
            &silva.public_id,
            current.version,
            &body(json!({"name": "The Silvas", "custom:follows": false})),
            context(),
        )
        .await
        .expect("renamed by hand");
    let rita = admin
        .update_record(
            "custom:member",
            &rita.public_id,
            rita.version,
            &body(json!({"custom:current": true})),
            context(),
        )
        .await
        .expect("rita back");
    assert_eq!(name(&admin, &silva).await, "The Silvas");
    // Turned back on, before the household is saved.
    assert_eq!(
        admin
            .get_record("custom:household", &silva.public_id, false)
            .await
            .expect("silva")
            .version,
        current.version,
        "nothing was set while naming was off"
    );
    let silva = admin
        .update_record(
            "custom:household",
            &silva.public_id,
            current.version,
            &body(json!({"custom:follows": true})),
            context(),
        )
        .await
        .expect("naming on");
    assert_eq!(silva.name, "Ana Sousa, João Silva & Rita Costa");

    // Moving a membership names both households.
    let costa = admin
        .create_record(
            "custom:household",
            &body(json!({"name": "Costa", "custom:follows": true})),
            context(),
        )
        .await
        .expect("costa");
    admin
        .update_record(
            "custom:member",
            &rita.public_id,
            rita.version,
            &body(json!({"custom:household": costa.public_id})),
            context(),
        )
        .await
        .expect("rita moves");
    assert_eq!(name(&admin, &silva).await, "Ana Sousa & João Silva");
    assert_eq!(name(&admin, &costa).await, "Rita Costa");

    // At most ten records, in the order they joined.
    let big = admin
        .create_record(
            "custom:household",
            &body(json!({"name": "Big", "custom:follows": true})),
            context(),
        )
        .await
        .expect("big");
    let names = [
        "A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "A9", "A10", "A11",
    ];
    for first in names {
        let person = admin
            .create_record(
                "custom:contact",
                &body(json!({"name": first, "custom:first": first, "custom:last": "Big"})),
                context(),
            )
            .await
            .expect("big contact");
        admin
            .create_record("custom:member", &join(&big, &person), context())
            .await
            .expect("big member");
    }
    assert_eq!(
        name(&admin, &big).await,
        "A1, A2, A3, A4, A5, A6, A7, A8, A9 & A10 Big"
    );

    // It reads as the system: a member who sees only their own contacts
    // still names the household after everyone in it.
    let role = Uuid::now_v7();
    let member = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    for api in ["custom:household", "custom:contact", "custom:member"] {
        admin
            .set_object_permission(
                api,
                role,
                AccessFlags {
                    read: true,
                    create: true,
                    edit: true,
                    ..AccessFlags::default()
                },
                context(),
            )
            .await
            .expect("access");
    }
    let marta = member
        .create_record(
            "custom:contact",
            &body(json!({"name": "Marta Silva", "custom:first": "Marta", "custom:last": "Silva"})),
            context(),
        )
        .await
        .expect("marta");
    assert!(
        member
            .get_record("custom:contact", &contacts[1].public_id, false)
            .await
            .is_err(),
        "the member cannot see João"
    );
    member
        .create_record("custom:member", &join(&silva, &marta), context())
        .await
        .expect("marta joins");
    assert_eq!(name(&admin, &silva).await, "Ana Sousa & João & Marta Silva");

    // A filter's subquery reads fields too (ADR 0045 E1).
    let mut vip = field("vip", FieldType::Boolean);
    vip.indexed = true;
    admin
        .create_field("custom:contact", vip, context())
        .await
        .expect("vip");
    admin
        .create_automation(
            "custom:member",
            automation(json!({
                "name": "household_name_vip", "trigger": "create_or_update",
                "timing": "after_save",
                "actions": [compose(json!({
                    "filter": "custom:contact IN (SELECT id FROM custom:contact WHERE custom:vip = true)"}))]})),
            context(),
        )
        .await
        .expect("subquery automation");

    // Fields an active action reads cannot be deleted: the related
    // records' lookups, filter and text, wherever a path reaches them.
    for (api_name, field_name) in [
        ("custom:contact", "custom:first"),
        ("custom:contact", "custom:last"),
        ("custom:member", "custom:contact"),
        ("custom:member", "custom:household"),
        ("custom:member", "custom:current"),
        ("custom:household", "custom:follows"),
        ("custom:contact", "custom:vip"),
    ] {
        let definition = admin
            .describe(api_name)
            .await
            .expect("describe")
            .0
            .fields
            .into_iter()
            .find(|field| field.api_name == field_name)
            .expect("field");
        assert!(
            matches!(
                admin
                    .delete_field(api_name, field_name, definition.version, context())
                    .await,
                Err(ObjectError::Conflict("objects.field_in_use"))
            ),
            "{field_name}"
        );
    }
    // One it does not read can go.
    let notes = admin
        .describe("custom:contact")
        .await
        .expect("describe")
        .0
        .fields
        .into_iter()
        .find(|field| field.api_name == "custom:notes")
        .expect("notes");
    admin
        .delete_field("custom:contact", "custom:notes", notes.version, context())
        .await
        .expect("notes deleted");
}
