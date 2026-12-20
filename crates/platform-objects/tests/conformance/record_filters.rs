//! Lookup filters that name the record being edited and look through a
//! relationship object (ADR 0045 E1), on every backend: `$record.id` and
//! `IN (SELECT ...)`, read as the member.

use super::{body, caller, codes, context, field, object, option, service};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const FILTER: &str = "id IN (SELECT custom:contact FROM custom:property_contact \
                      WHERE custom:property = $record.id AND custom:current = true)";

fn names(result: &QueryResult) -> Vec<String> {
    let mut names: Vec<String> = result
        .rows
        .iter()
        .filter_map(|row| row.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

async fn query(service: &ObjectService, q: &str) -> Result<QueryResult, ObjectError> {
    service
        .query(QueryRequest {
            q: q.into(),
            ..QueryRequest::default()
        })
        .await
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(
            tenant,
            Uuid::now_v7(),
            &[OBJECTS_MANAGE_PERMISSION, RECORDS_MODIFY_ALL_PERMISSION],
            &[],
        ),
    );
    let role = Uuid::now_v7();
    let member = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));

    for (name, label) in [("contact", "Contact"), ("property", "Property")] {
        admin
            .create_object(object(name, label), context())
            .await
            .expect("object");
    }
    // Relationships are private: each member sees the ones they own.
    let mut relationship = object("property_contact", "Property contact");
    relationship.sharing_model = Some(SharingModel::Private);
    admin
        .create_object(relationship, context())
        .await
        .expect("relationship");
    for (name, target) in [
        ("property", "custom:property"),
        ("contact", "custom:contact"),
    ] {
        let mut lookup = field(name, FieldType::Lookup);
        lookup.reference_object = Some(target.into());
        admin
            .create_field("custom:property_contact", lookup, context())
            .await
            .expect("relationship lookup");
    }
    // An indexed picklist compares exactly too, but holds no record ID.
    let mut kind = field("kind", FieldType::Picklist);
    kind.indexed = true;
    kind.options = vec![option("person", true), option("company", false)];
    admin
        .create_field("custom:contact", kind, context())
        .await
        .expect("kind");
    let mut current = field("current", FieldType::Boolean);
    current.indexed = true;
    admin
        .create_field("custom:property_contact", current, context())
        .await
        .expect("current");
    for api in [
        "custom:contact",
        "custom:property",
        "custom:property_contact",
    ] {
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

    // Setting the filter checks it runs, as for any filter.
    let primary = |filter: &str| {
        let mut primary = field("primary_contact", FieldType::Lookup);
        primary.reference_object = Some("custom:contact".into());
        primary.lookup_filter = Some(filter.into());
        primary
    };
    for (filter, code) in [
        // A subquery selects id or a lookup.
        (
            "id IN (SELECT custom:current FROM custom:property_contact)",
            "query.subquery_invalid",
        ),
        // ... naming records of the object the outer value names.
        (
            "id IN (SELECT custom:property FROM custom:property_contact)",
            "query.subquery_invalid",
        ),
        // ... on its own object's fields, without following lookups.
        (
            "id IN (SELECT custom:contact FROM custom:property_contact \
             WHERE custom:property.name = 'x')",
            "query.too_complex",
        ),
        // ... and holding no subquery of its own.
        (
            "id IN (SELECT custom:contact FROM custom:property_contact WHERE custom:property \
             IN (SELECT id FROM custom:property))",
            "query.too_complex",
        ),
        (
            "id IN (SELECT custom:contact FROM custom:nope)",
            "query.object_unknown",
        ),
        (
            "name IN (SELECT id FROM custom:contact)",
            "query.operator_invalid",
        ),
        ("name = $record.id", "query.value_invalid"),
        ("custom:kind != $record.id", "query.value_invalid"),
        (
            "id IN (SELECT id FROM custom:contact) OR id IN (SELECT id FROM custom:contact) \
             OR id IN (SELECT id FROM custom:contact)",
            "query.too_complex",
        ),
    ] {
        let error = admin
            .create_field("custom:property", primary(filter), context())
            .await
            .expect_err(filter);
        assert_eq!(codes(&error), [code], "{filter}");
    }
    admin
        .create_field("custom:property", primary(FILTER), context())
        .await
        .expect("filtered by the record's relationships");

    // `$record.id` belongs to lookup filters only.
    let error = query(
        &admin,
        "SELECT name FROM custom:contact WHERE id = $record.id",
    )
    .await
    .expect_err("not in a query");
    assert_eq!(codes(&error), ["query.value_invalid"]);

    let contact = |name: &str| {
        let admin = admin.clone();
        let name = name.to_owned();
        async move {
            admin
                .create_record("custom:contact", &body(json!({"name": name})), context())
                .await
                .expect("contact")
        }
    };
    let ana = contact("Ana").await;
    let bruno = contact("Bruno").await;
    let carla = contact("Carla").await;
    let dina = contact("Dina").await;

    // A new record has no relationships yet: `$record.id` matches nothing.
    let error = admin
        .create_record(
            "custom:property",
            &body(json!({"name": "Rua Nova 1", "custom:primary_contact": ana.public_id})),
            context(),
        )
        .await
        .expect_err("not saved yet");
    assert_eq!(codes(&error), ["records.lookup_filter_mismatch"]);
    let house = admin
        .create_record(
            "custom:property",
            &body(json!({"name": "Rua Nova 1"})),
            context(),
        )
        .await
        .expect("house");
    let flat = admin
        .create_record(
            "custom:property",
            &body(json!({"name": "Rua Velha 2"})),
            context(),
        )
        .await
        .expect("flat");

    // Ana is a current contact of the house, Bruno a past one, Carla a
    // current contact of the flat only, and Dina has no relationship. The
    // member owns only Carla's relationship to the house.
    let relate = |service: &ObjectService, property: &Record, contact: &Record, current: bool| {
        let service = service.clone();
        let values = body(json!({
            "name": format!("{} at {}", contact.name, property.name),
            "custom:property": property.public_id,
            "custom:contact": contact.public_id,
            "custom:current": current,
        }));
        async move {
            service
                .create_record("custom:property_contact", &values, context())
                .await
                .expect("relationship")
        }
    };
    relate(&admin, &house, &ana, true).await;
    relate(&admin, &house, &bruno, false).await;
    relate(&admin, &flat, &carla, true).await;

    // Only a current contact of this property may be its primary contact.
    let house = admin
        .update_record(
            "custom:property",
            &house.public_id,
            house.version,
            &body(json!({"custom:primary_contact": ana.public_id})),
            context(),
        )
        .await
        .expect("Ana is current here");
    for other in [&bruno, &carla, &dina] {
        let error = admin
            .update_record(
                "custom:property",
                &house.public_id,
                house.version,
                &body(json!({"custom:primary_contact": other.public_id})),
                context(),
            )
            .await
            .expect_err("not a current contact here");
        assert_eq!(
            codes(&error),
            ["records.lookup_filter_mismatch"],
            "{}",
            other.name
        );
    }
    // A change that leaves the value as it was keeps it.
    let house = admin
        .update_record(
            "custom:property",
            &house.public_id,
            house.version,
            &body(json!({"name": "Rua Nova 1A"})),
            context(),
        )
        .await
        .expect("kept");
    let house = admin
        .update_record(
            "custom:property",
            &house.public_id,
            house.version,
            &body(json!({"custom:primary_contact": null})),
            context(),
        )
        .await
        .expect("cleared");

    // The picker offers the record's current contacts; a new record has none.
    let candidates = |service: &ObjectService, record: Option<String>| {
        let service = service.clone();
        async move {
            service
                .reference_candidates_for(
                    "custom:property",
                    "custom:primary_contact",
                    None,
                    record.as_deref(),
                    None,
                    None,
                )
                .await
        }
    };
    let offered = candidates(&admin, Some(house.public_id.clone()))
        .await
        .expect("house");
    assert_eq!(names(&offered), ["Ana"]);
    let offered = candidates(&admin, Some(flat.public_id.clone()))
        .await
        .expect("flat");
    assert_eq!(names(&offered), ["Carla"]);
    assert!(candidates(&admin, None).await.expect("new").rows.is_empty());
    // The record named must be one of the object's that the caller sees.
    for wrong in [ana.public_id.clone(), "0zz000000000000000".to_owned()] {
        assert!(matches!(
            candidates(&admin, Some(wrong)).await,
            Err(ObjectError::NotFound)
        ));
    }

    // The member sees only the relationships they may read: none of the
    // admin's, so nobody is offered and Ana is refused.
    assert!(candidates(&member, Some(house.public_id.clone()))
        .await
        .expect("member")
        .rows
        .is_empty());
    let error = member
        .update_record(
            "custom:property",
            &house.public_id,
            house.version,
            &body(json!({"custom:primary_contact": ana.public_id})),
            context(),
        )
        .await
        .expect_err("hidden relationship");
    assert_eq!(codes(&error), ["records.lookup_filter_mismatch"]);
    relate(&member, &house, &carla, true).await;
    let offered = candidates(&member, Some(house.public_id.clone()))
        .await
        .expect("member's own");
    assert_eq!(names(&offered), ["Carla"]);
    member
        .update_record(
            "custom:property",
            &house.public_id,
            house.version,
            &body(json!({"custom:primary_contact": carla.public_id})),
            context(),
        )
        .await
        .expect("the member's current contact");

    // A subquery serves ordinary queries too, NOT IN included, and through
    // a lookup on the outer side.
    let current = "SELECT custom:contact FROM custom:property_contact WHERE custom:current = true";
    let found = query(
        &admin,
        &format!("SELECT name FROM custom:contact WHERE id IN ({current})"),
    )
    .await
    .expect("in");
    assert_eq!(names(&found), ["Ana", "Carla"]);
    let found = query(
        &admin,
        &format!("SELECT name FROM custom:contact WHERE id NOT IN ({current})"),
    )
    .await
    .expect("not in");
    assert_eq!(names(&found), ["Bruno", "Dina"]);
    let found = query(
        &admin,
        &format!("SELECT name FROM custom:property WHERE custom:primary_contact IN ({current})"),
    )
    .await
    .expect("through a lookup");
    assert_eq!(names(&found), ["Rua Nova 1A"]);
    let found = query(
        &admin,
        &format!(
            "SELECT name FROM custom:property WHERE custom:primary_contact NOT IN ({current})"
        ),
    )
    .await
    .expect("not in, through a lookup");
    assert_eq!(names(&found), ["Rua Velha 2"]);
    let found = query(
        &member,
        &format!("SELECT name FROM custom:contact WHERE id IN ({current})"),
    )
    .await
    .expect("as the member");
    assert_eq!(names(&found), ["Carla"]);
}
