//! Fields shown for some picklist values on every backend (ADR 0045 E5):
//! a field may name a picklist of the same object and some of its values.
//! Forms show it only for those values, a required field is required only
//! then, and nothing is hidden from the API.

use super::{body, caller, codes, context, field, object, service};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

fn shown_for(field: &str, values: &[&str]) -> Option<ShownFor> {
    Some(ShownFor {
        field: field.into(),
        values: values.iter().map(|value| (*value).to_owned()).collect(),
    })
}

fn change(version: i64, shown_for: Option<ShownFor>) -> UpdateField {
    UpdateField {
        expected_version: version,
        label: None,
        description: None,
        required: None,
        indexed: None,
        searchable: None,
        track_history: None,
        max_length: None,
        options: None,
        default_value: None,
        position: None,
        formula: None,
        lookup_filter: None,
        shown_for: Some(shown_for),
        read_permission: None,
        write_permission: None,
        governance: Default::default(),
        read_only: None,
        reference_objects: None,
        plugin_settings: None,
    }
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
    admin
        .create_object(object("site", "Site"), context())
        .await
        .expect("site");
    let mut kind = field("kind", FieldType::Picklist);
    kind.options = serde_json::from_value(json!([
        {"value": "home", "label": "Home"},
        {"value": "business", "label": "Business"},
        {"value": "other", "label": "Other"},
    ]))
    .expect("options");
    let kind = admin
        .create_field("custom:site", kind, context())
        .await
        .expect("kind");
    admin
        .create_field("custom:site", field("notes", FieldType::Text), context())
        .await
        .expect("notes");

    // It names another active picklist of the same object, and some of its
    // values, each once.
    for (named, values) in [
        ("custom:notes", vec!["home"]),
        ("custom:missing", vec!["home"]),
        ("custom:kind", vec![]),
        ("custom:kind", vec!["shop"]),
        ("custom:kind", vec!["home", "home"]),
    ] {
        let mut company = field("company", FieldType::Text);
        company.shown_for = shown_for(named, &values);
        let refused = admin
            .create_field("custom:site", company, context())
            .await
            .expect_err("an invalid shown_for");
        assert_eq!(
            codes(&refused),
            ["objects.shown_for_invalid"],
            "{named} {values:?}"
        );
    }

    // A detail always has its master, so a master-detail field is shown
    // always.
    admin
        .create_object(object("region", "Region"), context())
        .await
        .expect("region");
    let mut master = field("region", FieldType::MasterDetail);
    master.reference_object = Some("custom:region".into());
    master.shown_for = shown_for("custom:kind", &["business"]);
    let refused = admin
        .create_field("custom:site", master, context())
        .await
        .expect_err("a master-detail field shown for some values");
    assert_eq!(codes(&refused), ["objects.shown_for_invalid"]);

    // A required company name for businesses, kept in the picklist's order.
    let mut company = field("company", FieldType::Text);
    company.required = true;
    company.shown_for = shown_for("custom:kind", &["other", "business"]);
    let company = admin
        .create_field("custom:site", company, context())
        .await
        .expect("company");
    assert_eq!(
        company.shown_for,
        shown_for("custom:kind", &["business", "other"])
    );
    let (described, _) = admin.describe("custom:site").await.expect("describe");
    assert_eq!(
        described
            .field("custom:company")
            .and_then(|field| field.shown_for.clone()),
        shown_for("custom:kind", &["business", "other"])
    );

    // Required only where it is shown: a home, or a site without a kind,
    // needs no company name; a business does.
    let home = admin
        .create_record(
            "custom:site",
            &body(json!({"name": "Flat", "custom:kind": "home"})),
            context(),
        )
        .await
        .expect("a home without a company");
    admin
        .create_record("custom:site", &body(json!({"name": "Plot"})), context())
        .await
        .expect("no kind, so no company");
    let refused = admin
        .create_record(
            "custom:site",
            &body(json!({"name": "Shop", "custom:kind": "business"})),
            context(),
        )
        .await
        .expect_err("a business needs a company");
    assert_eq!(codes(&refused), ["records.value_required"]);
    let refused = admin
        .update_record(
            "custom:site",
            &home.public_id,
            home.version,
            &body(json!({"custom:kind": "business"})),
            context(),
        )
        .await
        .expect_err("becoming a business needs a company");
    assert_eq!(codes(&refused), ["records.value_required"]);
    let business = admin
        .update_record(
            "custom:site",
            &home.public_id,
            home.version,
            &body(json!({"custom:kind": "business", "custom:company": "Silva Lda"})),
            context(),
        )
        .await
        .expect("a business with a company");

    // Presentation only: the value stays when the kind changes, and the API
    // still reads it.
    let back = admin
        .update_record(
            "custom:site",
            &business.public_id,
            business.version,
            &body(json!({"custom:kind": "home"})),
            context(),
        )
        .await
        .expect("a home again");
    assert_eq!(back.values.get("custom:company"), Some(&json!("Silva Lda")));

    // A picklist cannot be shown only for a field it controls.
    let mut size = field("size", FieldType::Picklist);
    size.options =
        serde_json::from_value(json!([{"value": "small", "label": "Small"}])).expect("options");
    size.shown_for = shown_for("custom:kind", &["business"]);
    admin
        .create_field("custom:site", size, context())
        .await
        .expect("size, for businesses");
    let refused = admin
        .update_field(
            "custom:site",
            "custom:kind",
            change(kind.version, shown_for("custom:size", &["small"])),
            context(),
        )
        .await
        .expect_err("a cycle");
    assert_eq!(codes(&refused), ["objects.shown_for_invalid"]);

    // The picklist stays while a field is shown for its values.
    let refused = admin
        .delete_field("custom:site", "custom:kind", kind.version, context())
        .await
        .expect_err("kind is in use");
    assert!(matches!(
        refused,
        ObjectError::Conflict("objects.field_in_use")
    ));

    // Cleared, the field shows, and is required, always.
    let company = admin
        .update_field(
            "custom:site",
            "custom:company",
            change(company.version, None),
            context(),
        )
        .await
        .expect("shown always");
    assert_eq!(company.shown_for, None);
    let refused = admin
        .create_record(
            "custom:site",
            &body(json!({"name": "Cabin", "custom:kind": "home"})),
            context(),
        )
        .await
        .expect_err("now always required");
    assert_eq!(codes(&refused), ["records.value_required"]);
}
