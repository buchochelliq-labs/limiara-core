//! Hierarchy lookups on every backend (ADR 0045 E3): a lookup to its own
//! object may form a hierarchy, whose writes are refused when they would
//! make a cycle or a chain deeper than ten levels.

use super::{body, caller, codes, context, field, object, service};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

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
        .create_object(object("account", "Account"), context())
        .await
        .expect("account");
    admin
        .create_object(object("region", "Region"), context())
        .await
        .expect("region");

    // Only a lookup to its own object forms a hierarchy.
    let mut elsewhere = field("region", FieldType::Lookup);
    elsewhere.reference_object = Some("custom:region".into());
    elsewhere.hierarchy = true;
    let refused = admin
        .create_field("custom:account", elsewhere, context())
        .await
        .expect_err("a lookup to another object");
    assert_eq!(codes(&refused), ["objects.hierarchy_not_allowed"]);
    let mut text = field("code", FieldType::Text);
    text.hierarchy = true;
    let refused = admin
        .create_field("custom:account", text, context())
        .await
        .expect_err("a text field");
    assert_eq!(codes(&refused), ["objects.hierarchy_not_allowed"]);

    let mut parent = field("parent", FieldType::Lookup);
    parent.reference_object = Some("custom:account".into());
    parent.hierarchy = true;
    let created = admin
        .create_field("custom:account", parent, context())
        .await
        .expect("parent account");
    assert!(created.hierarchy);
    let (described, _) = admin.describe("custom:account").await.expect("describe");
    assert!(described
        .field("custom:parent")
        .is_some_and(|field| field.hierarchy));

    let make = |name: &str, parent: Option<String>| {
        let admin = &admin;
        let name = name.to_owned();
        async move {
            admin
                .create_record(
                    "custom:account",
                    &body(json!({"name": name, "custom:parent": parent})),
                    context(),
                )
                .await
        }
    };
    let set_parent = |record: Record, parent: &str| {
        let admin = &admin;
        let parent = parent.to_owned();
        async move {
            admin
                .update_record(
                    "custom:account",
                    &record.public_id,
                    record.version,
                    &body(json!({"custom:parent": parent})),
                    context(),
                )
                .await
        }
    };

    // A record cannot be its own parent, directly or further up.
    let group = make("Group", None).await.expect("group");
    let branch = make("Branch", Some(group.public_id.clone()))
        .await
        .expect("branch");
    let shop = make("Shop", Some(branch.public_id.clone()))
        .await
        .expect("shop");
    let refused = set_parent(group.clone(), &group.public_id)
        .await
        .expect_err("itself");
    assert_eq!(codes(&refused), ["records.hierarchy_cycle"]);
    let refused = set_parent(group.clone(), &shop.public_id)
        .await
        .expect_err("below itself");
    assert_eq!(codes(&refused), ["records.hierarchy_cycle"]);
    // Moving within the tree is fine.
    let shop = set_parent(shop, &group.public_id).await.expect("moved up");

    // Deleting Branch clears Outlet's parent; if Group moves under Outlet
    // meanwhile, undeleting Branch leaves Outlet's parent cleared rather
    // than make a cycle (Group, Outlet, Branch, Group).
    let outlet = make("Outlet", Some(branch.public_id.clone()))
        .await
        .expect("outlet");
    let branch = admin
        .delete_record(
            "custom:account",
            &branch.public_id,
            branch.version,
            context(),
        )
        .await
        .expect("branch deleted");
    let group = set_parent(group, &outlet.public_id)
        .await
        .expect("under the outlet while Branch is in the bin");
    let (_, lookups) = admin
        .undelete_record_with_lookups(
            "custom:account",
            &branch.public_id,
            branch.version,
            context(),
        )
        .await
        .expect("branch undeleted");
    assert_eq!(lookups.restored, 0);
    assert_eq!(lookups.skipped.get(&SkipReason::Hierarchy), Some(&1));
    let outlet = admin
        .get_record("custom:account", &outlet.public_id, false)
        .await
        .expect("outlet");
    assert_eq!(outlet.values.get("custom:parent"), None);
    assert!(group.deleted_at.is_none());

    // Ten levels, the record included, and no more.
    let mut chain = vec![make("Level 1", None).await.expect("level 1")];
    for level in 2..=10 {
        let above = chain.last().map(|record| record.public_id.clone());
        chain.push(
            make(&format!("Level {level}"), above)
                .await
                .expect("within the limit"),
        );
    }
    let refused = make(
        "Level 11",
        chain.last().map(|record| record.public_id.clone()),
    )
    .await
    .expect_err("an eleventh level");
    assert_eq!(codes(&refused), ["records.hierarchy_too_deep"]);

    // Moving a record moves what hangs below it: Shop with one level below
    // fits under level 8, not under level 9.
    let till = make("Till", Some(shop.public_id.clone()))
        .await
        .expect("till");
    assert!(till.deleted_at.is_none());
    let refused = set_parent(shop.clone(), &chain[8].public_id)
        .await
        .expect_err("its child would be the eleventh level");
    assert_eq!(codes(&refused), ["records.hierarchy_too_deep"]);
    set_parent(shop, &chain[7].public_id)
        .await
        .expect("ten levels with its child");

    // Clearing the parent is always fine.
    let top = chain.remove(9);
    admin
        .update_record(
            "custom:account",
            &top.public_id,
            top.version,
            &body(json!({"custom:parent": null})),
            context(),
        )
        .await
        .expect("cleared");
}
