//! A field and the validation rules that guard it, changed together on
//! every backend: either the field and all its rules change, or nothing
//! does. The checks are the field's and the rules' own: a role that
//! customises the object may use them, others may not, and a rule must
//! name the field it guards.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const VISIT: &str = "custom:visit";

fn rule(name: &str, condition: &str, error_field: &str) -> CreateValidationRule {
    CreateValidationRule {
        name: name.into(),
        description: None,
        condition: condition.into(),
        message: format!("{name} failed"),
        error_field: Some(error_field.into()),
        active: Some(true),
    }
}

async fn rule_names(service: &ObjectService) -> Vec<(String, String)> {
    let mut names: Vec<(String, String)> = service
        .validation_rules(VISIT)
        .await
        .expect("rules")
        .into_iter()
        .map(|rule| (rule.name, rule.condition))
        .collect();
    names.sort();
    names
}

fn update(version: i64) -> UpdateField {
    serde_json::from_value(json!({"expected_version": version})).expect("update")
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    admin
        .create_object(object("visit", "Visit"), context())
        .await
        .expect("visit");
    admin
        .create_field(VISIT, field("other", FieldType::Number), context())
        .await
        .expect("another field");
    admin
        .create_validation_rule(
            VISIT,
            rule("other_positive", "custom:other < 0", "custom:other"),
            context(),
        )
        .await
        .expect("another field's rule");
    let role = Uuid::now_v7();
    admin
        .set_object_permission(
            VISIT,
            role,
            AccessFlags {
                read: true,
                create: true,
                customise: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("grant customise");
    let customiser = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    let stranger = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));

    // --- Created together ---------------------------------------------------
    let score = customiser
        .create_field_guarded(
            VISIT,
            field("score", FieldType::Number),
            vec![
                rule(
                    "score_minimum",
                    "AND(NOT(ISBLANK(custom:score)), custom:score < 0)",
                    "custom:score",
                ),
                rule("score_maximum", "custom:score > 10", "custom:score"),
            ],
            context(),
        )
        .await
        .expect("a customiser adds a field with its rules");
    assert_eq!(
        rule_names(&admin).await,
        vec![
            ("other_positive".into(), "custom:other < 0".into()),
            ("score_maximum".into(), "custom:score > 10".into()),
            (
                "score_minimum".into(),
                "AND(NOT(ISBLANK(custom:score)), custom:score < 0)".into()
            ),
        ]
    );
    let refused = customiser
        .create_record(
            VISIT,
            &body(json!({"name": "V", "custom:score": 11})),
            context(),
        )
        .await;
    assert!(
        matches!(refused, Err(ObjectError::Validation(_))),
        "the rules guard the field from the start: {refused:?}"
    );

    // --- All or nothing -----------------------------------------------------
    let broken = customiser
        .create_field_guarded(
            VISIT,
            field("level", FieldType::Number),
            vec![
                rule("level_ok", "custom:level > 3", "custom:level"),
                rule("level_broken", "custom:level >", "custom:level"),
            ],
            context(),
        )
        .await;
    assert!(
        matches!(broken, Err(ObjectError::Validation(_))),
        "{broken:?}"
    );
    let (visit, _) = admin.describe(VISIT).await.expect("visit");
    assert!(
        visit.field("custom:level").is_none(),
        "a refused rule leaves no field behind"
    );
    assert!(!rule_names(&admin)
        .await
        .iter()
        .any(|(name, _)| name == "level_ok"));

    // A rule must name the field it guards.
    let elsewhere = customiser
        .create_field_guarded(
            VISIT,
            field("grade", FieldType::Number),
            vec![rule("grade_other", "custom:other > 3", "custom:other")],
            context(),
        )
        .await;
    match elsewhere {
        Err(ObjectError::Validation(issues)) => assert!(issues
            .iter()
            .any(|issue| issue.code == "rules.error_field_invalid")),
        other => panic!("expected a validation error, got {other:?}"),
    }
    let (visit, _) = admin.describe(VISIT).await.expect("visit");
    assert!(visit.field("custom:grade").is_none());

    // --- Changed together -----------------------------------------------------
    let mut change = update(score.version);
    change.label = Some("Visit score".into());
    let changed = customiser
        .update_field_guarded(
            VISIT,
            "custom:score",
            change,
            FieldRules {
                set: vec![rule("score_maximum", "custom:score > 5", "custom:score")],
                // Another field's rule is not this field's to remove.
                remove: vec!["score_minimum".into(), "other_positive".into()],
            },
            context(),
        )
        .await
        .expect("change the field and its rules");
    assert_eq!(changed.label, "Visit score");
    assert_eq!(
        rule_names(&admin).await,
        vec![
            ("other_positive".into(), "custom:other < 0".into()),
            ("score_maximum".into(), "custom:score > 5".into()),
        ]
    );

    // A refused rule leaves the field as it was.
    let mut relabel = update(changed.version);
    relabel.label = Some("Renamed".into());
    let refused = customiser
        .update_field_guarded(
            VISIT,
            "custom:score",
            relabel,
            FieldRules {
                set: vec![rule("score_broken", "custom:score >", "custom:score")],
                remove: vec!["score_maximum".into()],
            },
            context(),
        )
        .await;
    assert!(
        matches!(refused, Err(ObjectError::Validation(_))),
        "{refused:?}"
    );
    let (visit, _) = admin.describe(VISIT).await.expect("visit");
    assert_eq!(
        visit
            .field("custom:score")
            .map(|field| field.label.as_str()),
        Some("Visit score")
    );
    assert!(rule_names(&admin)
        .await
        .iter()
        .any(|(name, _)| name == "score_maximum"));

    // A rule's name held by a rule guarding something else stays its own.
    let taken = customiser
        .update_field_guarded(
            VISIT,
            "custom:score",
            update(changed.version),
            FieldRules {
                set: vec![rule("other_positive", "custom:score > 2", "custom:score")],
                remove: Vec::new(),
            },
            context(),
        )
        .await;
    assert!(
        matches!(taken, Err(ObjectError::Conflict("rules.name_taken"))),
        "{taken:?}"
    );
    // However the name is spaced: rules keep their names trimmed.
    let padded = customiser
        .update_field_guarded(
            VISIT,
            "custom:score",
            update(changed.version),
            FieldRules {
                set: vec![rule(" other_positive ", "custom:score > 2", "custom:score")],
                remove: Vec::new(),
            },
            context(),
        )
        .await;
    assert!(
        matches!(padded, Err(ObjectError::Conflict("rules.name_taken"))),
        "{padded:?}"
    );
    assert!(rule_names(&admin)
        .await
        .contains(&("other_positive".into(), "custom:other < 0".into())));

    // --- The same checks as the field's own routes ---------------------------
    assert!(matches!(
        stranger
            .create_field_guarded(
                VISIT,
                field("hidden", FieldType::Number),
                vec![rule("hidden_max", "custom:hidden > 1", "custom:hidden")],
                context(),
            )
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    assert!(matches!(
        stranger
            .update_field_guarded(
                VISIT,
                "custom:score",
                update(changed.version),
                FieldRules {
                    set: Vec::new(),
                    remove: vec!["score_maximum".into()],
                },
                context(),
            )
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    // Field permissions stay with administrators, rules or not.
    let mut permitted = field("secret", FieldType::Number);
    permitted.read_permission = Some("objects.manage".into());
    assert!(matches!(
        customiser
            .create_field_guarded(VISIT, permitted, Vec::new(), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));
}
