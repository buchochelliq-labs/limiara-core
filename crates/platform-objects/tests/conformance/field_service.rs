//! The Field Service plugin's objects on every backend (ADR 0041 slice 6):
//! installing it creates Request, Job, Visit and Checklist item on their
//! paths and sharing models; a request leads to a job, the job to visits
//! and a visit to its checklist, all through ordinary record writes the
//! engine validates; visits stay private to the member they are assigned
//! to, unless a role may view them all; the starting automations note when
//! things happen; and the plugin's reports run as their viewer.

use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use platform_objects::composite::CompositeOutcome;
use platform_objects::replica_definitions::RemoteObject;
use platform_objects::service::ListRecords;
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "platform.fieldservice";
const REQUEST: &str = "platform.fieldservice:request";
const JOB: &str = "platform.fieldservice:job";
const VISIT: &str = "platform.fieldservice:visit";
const CHECKLIST_ITEM: &str = "platform.fieldservice:checklist_item";
const STATUS: &str = "platform.fieldservice:status";
const CONTACTS: &str = "platform.contacts";
const PERSON: &str = "platform.contacts:person";
const ORGANISATION: &str = "platform.contacts:organisation";
const SCHEDULED_START: &str = "platform.fieldservice:scheduled_start";
const SCHEDULED_END: &str = "platform.fieldservice:scheduled_end";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

pub fn field_service() -> Manifest {
    Manifest::parse_toml(include_str!(
        "../../../../plugins/field-service/plugin.toml"
    ))
    .expect("the Field Service manifest parses")
}

fn value<'a>(record: &'a Record, name: &str) -> Option<&'a Value> {
    record
        .values
        .get(&field(name))
        .filter(|value| !value.is_null())
}

/// One of Field Service's guided creates, `name`, as `who` may use it.
async fn guided_create(
    who: &ObjectService,
    manifest: &Manifest,
    name: &str,
) -> ResolvedGuidedCreate {
    let guided = who
        .resolve_guided_creates(&[manifest])
        .await
        .expect("guided creates");
    let id = format!("{PLUGIN}:{name}");
    guided
        .into_iter()
        .find(|guided| guided.id == id)
        .unwrap_or_else(|| panic!("{id} is served"))
}

/// Each step's name, kind, whether it is a fallback, and the fields it asks.
fn step_shapes(guided: &ResolvedGuidedCreate) -> Vec<(&str, &str, bool, Vec<String>)> {
    guided
        .steps
        .iter()
        .map(|step| {
            (
                step.name.as_str(),
                step.kind,
                step.fallback,
                step.fields.clone(),
            )
        })
        .collect()
}

/// What enabling Field Service reports its guided creates lack, as
/// (guided create, item).
async fn unresolved(installer: &ObjectService, manifest: &Manifest) -> Vec<(String, String)> {
    installer
        .check_plugin_guided_creates(manifest)
        .await
        .expect("checked")
        .into_iter()
        .map(|issue| (issue.guided_create, issue.item))
        .collect()
}

/// `items` reported for each of New request and New job.
fn for_both(items: &[&str]) -> Vec<(String, String)> {
    ["new_request", "new_job"]
        .iter()
        .flat_map(|guided| {
            items
                .iter()
                .map(|item| ((*guided).to_owned(), (*item).to_owned()))
        })
        .collect()
}

/// The quick actions a member is offered on the Next visit card, by name,
/// with the card's checklist as (name, done, required, editable).
async fn next_card(
    member: &ObjectService,
    plugins: &[&Manifest],
) -> (
    Option<(String, Option<i64>)>,
    Vec<String>,
    Option<Vec<(String, bool, bool, bool)>>,
) {
    let answer = member
        .answer_dashboard_card(plugins, "platform.fieldservice:next_visit", true)
        .await
        .expect("the next visit card");
    let CardBody::Next {
        record,
        actions,
        checklist,
        ..
    } = answer.body
    else {
        panic!("a next card: {answer:?}")
    };
    (
        record.map(|record| (record.id, record.version)),
        actions.into_iter().map(|action| action.name).collect(),
        checklist.map(|checklist| {
            checklist
                .items
                .into_iter()
                .map(|item| {
                    (
                        item.name.as_str().unwrap_or_default().to_owned(),
                        item.done,
                        item.required,
                        item.editable,
                    )
                })
                .collect()
        }),
    )
}

/// The Next visit card's actions with the fields each asks for, and the
/// fields it shows through the visit's job, as (key, value).
/// The `next` card's actions as the member gets them: each one's name,
/// whether it confirms and whether it prepares a message.
async fn next_card_flags(
    member: &ObjectService,
    plugins: &[&Manifest],
) -> Vec<(String, bool, bool)> {
    let answer = member
        .answer_dashboard_card(plugins, "platform.fieldservice:next_visit", true)
        .await
        .expect("the next visit card");
    let CardBody::Next { actions, .. } = answer.body else {
        panic!("a next card: {answer:?}")
    };
    actions
        .into_iter()
        .map(|action| (action.name, action.confirm, action.message))
        .collect()
}

/// The way to the Next visit card's visit, as a device's page is told of it.
async fn next_card_journey(member: &ObjectService, plugins: &[&Manifest]) -> Option<CardJourney> {
    let answer = member
        .answer_dashboard_card_with_map(plugins, "platform.fieldservice:next_visit", true)
        .await
        .expect("the next visit card");
    let CardBody::Next { journey, .. } = answer.body else {
        panic!("a next card: {answer:?}")
    };
    journey.map(|journey| *journey)
}

async fn next_card_detail(
    member: &ObjectService,
    plugins: &[&Manifest],
) -> (Vec<(String, Vec<String>)>, Vec<(String, Value)>) {
    let answer = member
        .answer_dashboard_card(plugins, "platform.fieldservice:next_visit", true)
        .await
        .expect("the next visit card");
    let CardBody::Next {
        record, actions, ..
    } = answer.body
    else {
        panic!("a next card: {answer:?}")
    };
    (
        actions
            .into_iter()
            .map(|action| {
                (
                    action.name,
                    action.fields.into_iter().map(|field| field.key).collect(),
                )
            })
            .collect(),
        record
            .map(|record| {
                record
                    .through
                    .into_iter()
                    .map(|field| (field.key, field.value))
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// Field Service with a write permission on some of Visit's fields, as a
/// workspace that guards them would have it.
fn field_service_guarding(fields: &[(&str, &str)]) -> Manifest {
    let mut manifest = field_service();
    for (name, permission) in fields {
        manifest.permissions.push(plugin_contract::PermissionDecl {
            id: (*permission).to_owned(),
            description: format!("Change a visit's {name}"),
        });
        let visit = manifest
            .objects
            .iter_mut()
            .find(|object| object.name == "visit")
            .expect("visit");
        let declared = visit
            .fields
            .iter_mut()
            .find(|field| field.name == *name)
            .expect("field");
        declared.write_permission = Some((*permission).to_owned());
    }
    manifest
}

/// The codes a refused save answers.
fn refusals(result: Result<Record, ObjectError>) -> Vec<&'static str> {
    result.err().map(|error| codes(&error)).unwrap_or_default()
}

/// Runs an action, and once it landed sends it again as a client does that
/// never heard so: every action refuses that as a conflict and changes
/// nothing (ADR 0041 §8).
async fn run_action(
    member: &ObjectService,
    visit: &Record,
    action: &str,
    values: Value,
) -> Result<Record, ObjectError> {
    let send = || {
        member.run_quick_action(
            VISIT,
            &visit.public_id,
            action,
            RunQuickAction {
                expected_version: visit.version,
                values: values.as_object().cloned().unwrap_or_default(),
            },
            context(),
        )
    };
    let landed = send().await?;
    assert!(
        matches!(send().await, Err(ObjectError::VersionConflict)),
        "{action} sent again"
    );
    let now = member
        .get_record(VISIT, &visit.public_id, false)
        .await
        .expect("visit");
    assert_eq!(now.version, landed.version, "{action} landed once");
    Ok(landed)
}

/// My day (ADR 0041 §8, slice 7): a visit's quick actions, offered from
/// the statuses before them and run as the member through the engine; the
/// rules that keep a visit's times and checklist right; and the Next visit
/// card that offers them, with its checklist once the visit has started.
async fn my_day(
    store: &Arc<dyn ObjectStore>,
    tenant: Uuid,
    office: &ObjectService,
    (ana, ana_id, ana_role): (&ObjectService, Uuid, Uuid),
    dispatcher: &ObjectService,
    plugins: &[&Manifest],
    job: &Record,
) -> Report {
    let mut report = Report::default();
    // --- The plugin's own actions and rules ---------------------------------
    let actions = office.quick_actions(VISIT).await.expect("actions");
    let shapes: Vec<_> = actions
        .iter()
        .map(|action| {
            (
                action.name.as_str(),
                action.kind,
                action.owner_plugin.as_deref(),
                action
                    .offered_when
                    .as_ref()
                    .map(|condition| (condition.field.clone(), condition.values.clone())),
            )
        })
        .collect();
    let when = |values: &[&str]| {
        Some((
            STATUS.to_owned(),
            values.iter().map(|value| (*value).to_owned()).collect(),
        ))
    };
    assert_eq!(
        shapes,
        [
            (
                "on_my_way",
                QuickActionKind::Update,
                Some(PLUGIN),
                when(&["scheduled"])
            ),
            (
                "start",
                QuickActionKind::Update,
                Some(PLUGIN),
                when(&["scheduled", "on_the_way"])
            ),
            (
                "done",
                QuickActionKind::Update,
                Some(PLUGIN),
                when(&["in_progress"])
            ),
            (
                "not_going",
                QuickActionKind::Update,
                Some(PLUGIN),
                when(&["on_the_way"])
            ),
        ]
    );
    // On my way and Start ask for nothing: one press sets the status.
    assert!(actions[0].fields.is_empty(), "{:?}", actions[0].fields);
    assert!(actions[1].fields.is_empty(), "{:?}", actions[1].fields);
    assert_eq!(actions[2].fields, [field("completion_notes")]);
    assert_eq!(actions[2].presets.get(STATUS), Some(&json!("done")));
    // Done always asks for a second press, whatever it asks for, and so does
    // Not going, which takes On my way back; the others are one press.
    assert_eq!(
        actions
            .iter()
            .map(|action| action.confirm)
            .collect::<Vec<_>>(),
        [false, false, true, true]
    );
    assert!(actions[3].fields.is_empty() && actions[3].message.is_none());
    assert_eq!(actions[3].presets.get(STATUS), Some(&json!("scheduled")));
    // On my way asks for nothing and still prepares its message (ADR 0041
    // §9): a presets-only action may carry one. Done confirms and has none.
    assert!(actions[0].message.is_some(), "On my way prepares a message");
    assert!(actions[1].message.is_none() && actions[2].message.is_none());
    // They follow the manifest: the workspace changes and deletes neither.
    assert!(matches!(
        office
            .update_quick_action(
                VISIT,
                "start",
                serde_json::from_value(
                    json!({"expected_version": actions[1].version, "label": "Go"})
                )
                .expect("update"),
                context(),
            )
            .await,
        Err(ObjectError::Conflict("objects.plugin_owned"))
    ));
    assert!(matches!(
        office
            .delete_quick_action(VISIT, "start", actions[1].version, context())
            .await,
        Err(ObjectError::Conflict("objects.plugin_owned"))
    ));
    let rules = office.validation_rules(VISIT).await.expect("rules");
    let names: Vec<_> = rules
        .iter()
        .map(|rule| (rule.name.as_str(), rule.owner_plugin.as_deref()))
        .collect();
    assert_eq!(
        names,
        [
            ("done_stays_done", Some(PLUGIN)),
            ("finished_after_started", Some(PLUGIN)),
            ("required_checklist_done", Some(PLUGIN)),
            ("scheduled_end_after_start", Some(PLUGIN)),
        ]
    );
    let rule = &rules[3];
    assert!(matches!(
        office
            .update_validation_rule(
                VISIT,
                &rule.name,
                serde_json::from_value(
                    json!({"expected_version": rule.version, "message": "Mine now"})
                )
                .expect("update"),
                context(),
            )
            .await,
        Err(ObjectError::Conflict("objects.plugin_owned"))
    ));
    assert!(matches!(
        office
            .delete_validation_rule(VISIT, &rule.name, rule.version, context())
            .await,
        Err(ObjectError::Conflict("objects.plugin_owned"))
    ));
    // Switching a plugin's rule off takes an administrator who manages
    // objects: customising Visit is not enough.
    let customisers = Uuid::now_v7();
    office
        .set_object_permission(
            VISIT,
            customisers,
            AccessFlags {
                read: true,
                customise: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("customise visits");
    let customiser = service(store, caller(tenant, Uuid::now_v7(), &[], &[customisers]));
    let switch = |rule: &ValidationRule, active: bool| {
        serde_json::from_value::<UpdateValidationRule>(
            json!({"expected_version": rule.version, "active": active}),
        )
        .expect("update")
    };
    let required = rules
        .iter()
        .find(|rule| rule.name == "required_checklist_done")
        .expect("required checklist rule");
    assert!(matches!(
        customiser
            .update_validation_rule(VISIT, &required.name, switch(required, false), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    // A workspace rule the customiser may still switch.
    let own = customiser
        .create_validation_rule(
            VISIT,
            CreateValidationRule {
                name: "named".into(),
                description: None,
                condition: "ISBLANK(name)".into(),
                message: "Name it".into(),
                error_field: None,
                active: None,
            },
            context(),
        )
        .await
        .expect("a workspace rule");
    let own = customiser
        .update_validation_rule(VISIT, "named", switch(&own, false), context())
        .await
        .expect("switched off by its customiser");
    customiser
        .delete_validation_rule(VISIT, "named", own.version, context())
        .await
        .expect("deleted");
    // Switched off by an administrator, it stays off through an upgrade
    // that changes it.
    let off = office
        .update_validation_rule(VISIT, &required.name, switch(required, false), context())
        .await
        .expect("switched off");
    let mut reworded = field_service();
    reworded
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .and_then(|object| {
            object
                .validation_rules
                .iter_mut()
                .find(|rule| rule.name == "required_checklist_done")
        })
        .expect("declared")
        .message = "Tick every required item first.".into();
    service(
        store,
        ObjectCaller::plugin_installer(tenant, Uuid::now_v7(), PLUGIN),
    )
    .install_plugin_objects(&reworded, context())
    .await
    .expect("upgrade");
    let upgraded = office
        .validation_rules(VISIT)
        .await
        .expect("rules")
        .into_iter()
        .find(|rule| rule.name == "required_checklist_done")
        .expect("still there");
    assert_eq!(upgraded.message, "Tick every required item first.");
    assert!(!upgraded.active, "kept off through the upgrade");
    let on = office
        .update_validation_rule(VISIT, &upgraded.name, switch(&upgraded, true), context())
        .await
        .expect("switched on");
    assert!(on.active && on.version > off.version);
    service(
        store,
        ObjectCaller::plugin_installer(tenant, Uuid::now_v7(), PLUGIN),
    )
    .install_plugin_objects(&field_service(), context())
    .await
    .expect("as shipped");

    // The workspace's own actions may be offered by a picklist's values
    // too: an update action's, naming one of the object's picklists and its
    // values.
    let offered = |field: &str, values: Value| {
        serde_json::from_value::<CreateQuickAction>(json!({
            "name": "cancel", "label": "Cancel", "kind": "update",
            "fields": [STATUS], "presets": {STATUS: "cancelled"},
            "offered_when": {"field": field, "values": values},
        }))
        .expect("input")
    };
    for (field_name, values) in [
        (STATUS.to_owned(), json!(["gone"])),
        (STATUS.to_owned(), json!([])),
        (field("address"), json!(["scheduled"])),
    ] {
        let refused = office
            .create_quick_action(VISIT, offered(&field_name, values), context())
            .await
            .expect_err("refused");
        assert!(
            codes(&refused).contains(&"quick_actions.offered_when_invalid"),
            "{refused:?}"
        );
    }
    // RELATEDCOUNT counts records that point at the record, in a rule only.
    for condition in [
        "RELATEDCOUNT('platform.fieldservice:job', 'platform.fieldservice:visit') > 0",
        "RELATEDCOUNT('platform.fieldservice:checklist_item', 'platform.fieldservice:position') > 0",
        "RELATEDCOUNT('platform.fieldservice:checklist_item', 'platform.fieldservice:visit', 'ISBLANK(platform.fieldservice:visit.name)') > 0",
        "RELATEDCOUNT(platform.fieldservice:status, 'platform.fieldservice:visit') > 0",
    ] {
        let refused = office
            .create_validation_rule(
                VISIT,
                CreateValidationRule {
                    name: "counted".into(),
                    description: None,
                    condition: condition.into(),
                    message: "No".into(),
                    error_field: None,
                    active: None,
                },
                context(),
            )
            .await
            .expect_err("refused");
        assert_eq!(codes(&refused), ["rules.condition_invalid"], "{condition}");
    }
    let refused = office
        .create_field(
            VISIT,
            serde_json::from_value(json!({
                "name": "items", "label": "Items", "field_type": "formula",
                "formula": "RELATEDCOUNT('platform.fieldservice:checklist_item', 'platform.fieldservice:visit')",
                "formula_type": "number",
            }))
            .expect("field"),
            context(),
        )
        .await
        .expect_err("not in a formula field");
    assert!(
        format!("{refused:?}").contains("only be used in validation rules"),
        "{refused:?}"
    );

    // An upgrade changes nothing that is already as declared.
    let installer = service(
        store,
        ObjectCaller::plugin_installer(tenant, Uuid::now_v7(), PLUGIN),
    );
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("reinstall");
    let again = office.quick_actions(VISIT).await.expect("actions");
    assert_eq!(
        again
            .iter()
            .map(|action| action.version)
            .collect::<Vec<_>>(),
        actions
            .iter()
            .map(|action| action.version)
            .collect::<Vec<_>>()
    );

    // A workspace action or rule of a name the plugin comes to declare
    // does not keep the plugin's out: the plugin's is installed, and the
    // workspace's is kept under a free name, audited.
    let mut without = field_service();
    let visit_decl = without
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .expect("visit");
    visit_decl
        .quick_actions
        .retain(|action| action.name != "done");
    visit_decl
        .validation_rules
        .retain(|rule| rule.name != "finished_after_started");
    installer
        .install_plugin_objects(&without, context())
        .await
        .expect("without done");
    office
        .create_quick_action(
            VISIT,
            serde_json::from_value(json!({
                "name": "done", "label": "Finish", "kind": "update",
                "fields": [field("completion_notes")],
            }))
            .expect("input"),
            context(),
        )
        .await
        .expect("the workspace's own done");
    office
        .create_validation_rule(
            VISIT,
            CreateValidationRule {
                name: "finished_after_started".into(),
                description: None,
                condition: "ISBLANK(name)".into(),
                message: "Name it".into(),
                error_field: None,
                active: None,
            },
            context(),
        )
        .await
        .expect("the workspace's own rule");
    let installed = installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("reinstall");
    assert!(installed.skipped.is_empty(), "{:?}", installed.skipped);
    assert_eq!(
        installed.renamed,
        [
            "visit/quick_actions/done".to_owned(),
            "visit/validation_rules/finished_after_started".to_owned(),
        ]
    );
    report.renamed += 2;
    let listed = office.quick_actions(VISIT).await.expect("actions");
    let owners: Vec<_> = listed
        .iter()
        .map(|action| {
            (
                action.name.as_str(),
                action.owner_plugin.as_deref(),
                action.label.as_str(),
            )
        })
        .collect();
    assert!(
        owners.contains(&("done", Some(PLUGIN), "Done")),
        "{owners:?}"
    );
    assert!(owners.contains(&("done_2", None, "Finish")), "{owners:?}");
    let kept = listed
        .iter()
        .find(|action| action.name == "done_2")
        .expect("the workspace's, renamed");
    assert_eq!(kept.fields, [field("completion_notes")]);
    office
        .delete_quick_action(VISIT, "done_2", kept.version, context())
        .await
        .expect("the workspace's done deleted");
    let rules_now = office.validation_rules(VISIT).await.expect("rules");
    let plugin_rule = rules_now
        .iter()
        .find(|rule| rule.name == "finished_after_started")
        .expect("the plugin's rule");
    assert_eq!(plugin_rule.owner_plugin.as_deref(), Some(PLUGIN));
    let kept_rule = rules_now
        .iter()
        .find(|rule| rule.name == "finished_after_started_2")
        .expect("the workspace's rule, renamed");
    assert_eq!(kept_rule.owner_plugin, None);
    assert_eq!(kept_rule.condition, "ISBLANK(name)");
    office
        .delete_validation_rule(VISIT, &kept_rule.name, kept_rule.version, context())
        .await
        .expect("deleted");
    // A rule that would pass the object's limit is skipped, audited, and
    // the installation goes on; with room again, the next one adds it.
    installer
        .install_plugin_objects(&without, context())
        .await
        .expect("without the rule");
    let present = office.validation_rules(VISIT).await.expect("rules").len();
    let mut fillers = Vec::new();
    for index in present..rules::RULES_PER_OBJECT_MAX {
        fillers.push(
            office
                .create_validation_rule(
                    VISIT,
                    CreateValidationRule {
                        name: format!("filler_{index}"),
                        description: None,
                        condition: "ISBLANK(name)".into(),
                        message: "Name it".into(),
                        error_field: None,
                        active: Some(false),
                    },
                    context(),
                )
                .await
                .expect("a filler"),
        );
    }
    let installed = installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("installed, without the rule");
    assert_eq!(
        installed.skipped,
        ["visit/validation_rules/finished_after_started"]
    );
    report.skipped += 1;
    for filler in fillers {
        office
            .delete_validation_rule(VISIT, &filler.name, filler.version, context())
            .await
            .expect("filler deleted");
    }
    let installed = installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("reinstall");
    assert!(installed.skipped.is_empty(), "{:?}", installed.skipped);
    assert!(installed.renamed.is_empty(), "{:?}", installed.renamed);
    assert_eq!(
        office
            .quick_actions(VISIT)
            .await
            .expect("actions")
            .iter()
            .map(|action| (action.name.as_str(), action.owner_plugin.as_deref()))
            .collect::<Vec<_>>(),
        [
            ("on_my_way", Some(PLUGIN)),
            ("start", Some(PLUGIN)),
            ("done", Some(PLUGIN)),
            ("not_going", Some(PLUGIN))
        ]
    );

    // A plugin's rule counts only its own objects' records, or a
    // dependency's: not those of an object the workspace made.
    office
        .create_object(super::object("visit_note", "Visit note"), context())
        .await
        .expect("a workspace object");
    let mut points = super::field("visit", FieldType::Lookup);
    points.reference_object = Some(VISIT.into());
    office
        .create_field("custom:visit_note", points, context())
        .await
        .expect("its lookup to visits");
    let mut counting_outside = field_service();
    counting_outside
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .expect("visit")
        .validation_rules
        .push(plugin_contract::ValidationRuleDecl {
            name: "no_notes".into(),
            description: None,
            condition: "RELATEDCOUNT('custom:visit_note', 'custom:visit') > 0".into(),
            message: "No notes".into(),
            error_field: None,
        });
    let refused = installer
        .install_plugin_objects(&counting_outside, context())
        .await
        .expect_err("counts a workspace object");
    assert!(
        codes(&refused).contains(&"rules.counting_outside_plugin"),
        "{refused:?}"
    );
    // A workspace rule's author counts only records they may all read: a
    // member who customises visits but may not view every checklist item
    // cannot count them; once they may, they can.
    let customisers = Uuid::now_v7();
    for (object, flags) in [
        (
            VISIT,
            AccessFlags {
                read: true,
                customise: true,
                ..AccessFlags::default()
            },
        ),
        (
            CHECKLIST_ITEM,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
        ),
    ] {
        office
            .set_object_permission(object, customisers, flags, context())
            .await
            .expect("customisers");
    }
    let customiser = service(store, caller(tenant, Uuid::now_v7(), &[], &[customisers]));
    let counting = || {
        CreateValidationRule {
        name: "open_items".into(),
        description: None,
        condition: "RELATEDCOUNT('platform.fieldservice:checklist_item', 'platform.fieldservice:visit') > 99".into(),
        message: "Too many items".into(),
        error_field: None,
        active: None,
    }
    };
    let refused = customiser
        .create_validation_rule(VISIT, counting(), context())
        .await
        .expect_err("may not count every item");
    assert_eq!(codes(&refused), ["rules.counting_not_allowed"]);
    office
        .set_object_permission(
            CHECKLIST_ITEM,
            customisers,
            AccessFlags {
                read: true,
                view_all: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("customisers view all");
    let counted = customiser
        .create_validation_rule(VISIT, counting(), context())
        .await
        .expect("may count them now");
    office
        .delete_validation_rule(VISIT, &counted.name, counted.version, context())
        .await
        .expect("deleted");
    // The same check holds when a rule is changed to count, and on import.
    office
        .set_object_permission(
            CHECKLIST_ITEM,
            customisers,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("customisers no longer view all");
    let plain = customiser
        .create_validation_rule(
            VISIT,
            CreateValidationRule {
                condition: "ISBLANK(name)".into(),
                ..counting()
            },
            context(),
        )
        .await
        .expect("a rule that counts nothing");
    let refused = customiser
        .update_validation_rule(
            VISIT,
            &plain.name,
            serde_json::from_value(json!({
                "expected_version": plain.version,
                "condition": counting().condition,
            }))
            .expect("update"),
            context(),
        )
        .await
        .expect_err("may not change it to count every item");
    assert_eq!(codes(&refused), ["rules.counting_not_allowed"]);
    office
        .delete_validation_rule(VISIT, &plain.name, plain.version, context())
        .await
        .expect("deleted");
    let migrator = service(store, ObjectCaller::migrator(tenant, Uuid::now_v7()));
    let refused = migrator
        .import_validation_rule(VISIT, counting(), context())
        .await
        .expect_err("an import counts only what its author may read");
    assert_eq!(codes(&refused), ["rules.counting_not_allowed"]);

    // Workspace actions on visits never crowd out the card's own.
    let mut extras = Vec::new();
    for name in ["note_one", "note_two", "note_three"] {
        extras.push(
            office
                .create_quick_action(
                    VISIT,
                    serde_json::from_value(json!({
                        "name": name, "label": name, "kind": "update", "position": 0,
                        "fields": [field("completion_notes")],
                    }))
                    .expect("input"),
                    context(),
                )
                .await
                .expect("a workspace action"),
        );
    }

    // The job's client and instructions, which the card shows.
    let job = office
        .update_record(
            JOB,
            &job.public_id,
            job.version,
            &body(json!({field("instructions"): "Key under the mat"})),
            context(),
        )
        .await
        .expect("instructions");
    let job = &job;

    // --- A visit today, scheduled to end after it starts --------------------
    let now = chrono::Utc::now();
    let start = now.to_rfc3339();
    let backwards = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "Today's visit",
                field("job"): job.public_id,
                SCHEDULED_START: start,
                SCHEDULED_END: (now - chrono::Duration::hours(1)).to_rfc3339(),
            })),
            context(),
        )
        .await;
    assert_eq!(refusals(backwards), ["records.validation_rule"]);
    let visit = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "Today's visit",
                field("job"): job.public_id,
                SCHEDULED_START: start,
                SCHEDULED_END: (now + chrono::Duration::hours(1)).to_rfc3339(),
            })),
            context(),
        )
        .await
        .expect("today's visit");
    let mut items = Vec::new();
    for (position, label, required) in [(1, "Check the boiler", true), (2, "Tidy up", false)] {
        items.push(
            ana.create_record(
                CHECKLIST_ITEM,
                &body(json!({
                    "name": label,
                    field("visit"): visit.public_id,
                    field("position"): position,
                    field("required"): required,
                })),
                context(),
            )
            .await
            .expect("an item"),
        );
    }

    // --- Before it starts: Navigate, On my way and Start --------------------
    let (record, offered, checklist) = next_card(ana, plugins).await;
    assert_eq!(record, Some((visit.public_id.clone(), Some(visit.version))));
    assert_eq!(offered, ["on_my_way", "start"]);
    assert_eq!(checklist, None, "no checklist before the visit starts");
    // The card says which prepares a message and which confirms.
    assert_eq!(
        next_card_flags(ana, plugins).await,
        [
            ("on_my_way".to_owned(), false, true),
            ("start".to_owned(), false, false),
        ]
    );
    // An action may both confirm and prepare a message: the card carries
    // both, and the action still asks for nothing.
    let mut confirming = field_service();
    confirming
        .objects
        .iter_mut()
        .find(|object| object.name == "visit")
        .and_then(|object| {
            object
                .quick_actions
                .iter_mut()
                .find(|action| action.name == "on_my_way")
        })
        .expect("on my way")
        .confirm = true;
    installer
        .install_plugin_objects(&confirming, context())
        .await
        .expect("on my way confirms");
    assert_eq!(
        next_card_flags(ana, plugins).await[0],
        ("on_my_way".to_owned(), true, true)
    );
    let on_my_way = office
        .quick_actions(VISIT)
        .await
        .expect("actions")
        .into_iter()
        .find(|action| action.name == "on_my_way")
        .expect("on my way");
    assert!(on_my_way.confirm && on_my_way.message.is_some() && on_my_way.fields.is_empty());
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("as shipped");
    // With the client and the job's instructions, read through the job.
    let (_, through) = next_card_detail(ana, plugins).await;
    assert_eq!(
        through,
        [
            (field("client_name"), json!("Maria Silva")),
            (field("instructions"), json!("Key under the mat")),
        ]
    );
    // A long value is cut on the server, so the card stays within a screen.
    let long = "Ring twice. ".repeat(420);
    let job_long = office
        .update_record(
            JOB,
            &job.public_id,
            job.version,
            &body(json!({field("instructions"): long})),
            context(),
        )
        .await
        .expect("long instructions");
    let (_, through) = next_card_detail(ana, plugins).await;
    let shown = through
        .iter()
        .find(|(key, _)| key == &field("instructions"))
        .and_then(|(_, value)| value.as_str())
        .expect("instructions shown");
    assert!(long.chars().count() > 5_000);
    assert_eq!(
        shown.chars().count(),
        dashboard_cards::THROUGH_TEXT_MAX + 1,
        "cut, with an ellipsis"
    );
    assert!(shown.ends_with('…'), "{shown}");
    let job = &office
        .update_record(
            JOB,
            &job_long.public_id,
            job_long.version,
            &body(json!({field("instructions"): "Key under the mat"})),
            context(),
        )
        .await
        .expect("instructions back");
    // A job the member cannot open shows nothing through it.
    office
        .set_object_permission(JOB, ana_role, AccessFlags::default(), context())
        .await
        .expect("no jobs");
    let (actions_without_jobs, through) = next_card_detail(ana, plugins).await;
    assert!(through.is_empty(), "{through:?}");
    assert_eq!(actions_without_jobs.len(), 2, "the visit's actions stay");
    office
        .set_object_permission(
            JOB,
            ana_role,
            AccessFlags {
                read: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("jobs again");
    // Nor does a field of the job hidden from the member.
    let mut hiding = field_service();
    hiding.permissions.push(plugin_contract::PermissionDecl {
        id: "platform.fieldservice.client_name.read".to_owned(),
        description: "Read a job's client name".to_owned(),
    });
    hiding
        .objects
        .iter_mut()
        .find(|object| object.name == "job")
        .and_then(|object| {
            object
                .fields
                .iter_mut()
                .find(|field| field.name == "client_name")
        })
        .expect("client name")
        .read_permission = Some("platform.fieldservice.client_name.read".to_owned());
    installer
        .install_plugin_objects(&hiding, context())
        .await
        .expect("client name hidden");
    let (_, through) = next_card_detail(ana, plugins).await;
    assert_eq!(
        through,
        [(field("instructions"), json!("Key under the mat"))],
        "the hidden client name is left out"
    );
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("client name shown");
    // Start sets the status, whatever the member sends for it.
    assert_eq!(
        refusals(run_action(ana, &visit, "start", json!({STATUS: "done"})).await),
        ["quick_actions.field_not_in_action"]
    );
    let unchanged = ana
        .get_record(VISIT, &visit.public_id, false)
        .await
        .expect("visit");
    assert_eq!(value(&unchanged, "status"), Some(&json!("scheduled")));
    // Each action only from the statuses before it.
    assert!(matches!(
        run_action(ana, &visit, "done", json!({})).await,
        Err(ObjectError::Conflict("quick_actions.not_offered"))
    ));
    // Against the version the member read.
    let mut stale = visit.clone();
    stale.version -= 1;
    assert!(matches!(
        run_action(ana, &stale, "on_my_way", json!({})).await,
        Err(ObjectError::VersionConflict)
    ));
    // Setting only what the action asks for.
    assert_eq!(
        refusals(
            run_action(
                ana,
                &visit,
                "on_my_way",
                json!({field("completion_notes"): "x"})
            )
            .await
        ),
        ["quick_actions.field_not_in_action"]
    );
    // A member who may read every visit but edit none runs none of them,
    // and an action that does not exist is not found.
    let readers = Uuid::now_v7();
    office
        .set_object_permission(
            VISIT,
            readers,
            AccessFlags {
                read: true,
                view_all: true,
                ..AccessFlags::default()
            },
            context(),
        )
        .await
        .expect("readers");
    let reader = service(store, caller(tenant, Uuid::now_v7(), &[], &[readers]));
    assert!(matches!(
        run_action(&reader, &visit, "on_my_way", json!({})).await,
        Err(ObjectError::PermissionDenied)
    ));
    assert!(matches!(
        run_action(ana, &visit, "teleport", json!({})).await,
        Err(ObjectError::NotFound)
    ));

    let on_the_way = run_action(ana, &visit, "on_my_way", json!({}))
        .await
        .expect("on my way");
    assert_eq!(value(&on_the_way, "status"), Some(&json!("on_the_way")));
    // The same action again at the version already used is a conflict.
    assert!(matches!(
        run_action(ana, &visit, "on_my_way", json!({})).await,
        Err(ObjectError::VersionConflict)
    ));
    let (_, offered, _) = next_card(ana, plugins).await;
    assert_eq!(offered, ["start"]);

    // --- The way there: only a device's page is told of it ------------------
    let journey = next_card_journey(ana, plugins).await.expect("on the way");
    assert_eq!(
        (journey.object.as_str(), journey.action.as_str()),
        (VISIT, "on_my_way")
    );
    assert_eq!(
        journey.address,
        format!(
            "{}|{}>{}",
            field("address"),
            field("job"),
            field("site_address")
        ),
        "the visit's own, else its job's"
    );
    assert_eq!(
        journey.to.expect("its job's")["line1"],
        json!("Rua Augusta 100"),
        "the visit has no address of its own yet"
    );
    assert!(journey.message, "the message may be sent again");
    let undo = journey.undo.expect("Ana may take it back");
    assert_eq!(undo.name, "not_going");
    assert!(undo.confirm, "asked once");
    let browser = ana
        .answer_dashboard_card(plugins, "platform.fieldservice:next_visit", true)
        .await
        .expect("the card in a browser");
    assert!(matches!(browser.body, CardBody::Next { journey: None, .. }));
    // Not going puts the visit back to scheduled, and the way there is over.
    let back = run_action(ana, &on_the_way, "not_going", json!({}))
        .await
        .expect("not going");
    assert_eq!(value(&back, "status"), Some(&json!("scheduled")));
    assert_eq!(next_card_journey(ana, plugins).await, None);
    assert!(matches!(
        run_action(ana, &back, "not_going", json!({})).await,
        Err(ObjectError::Conflict("quick_actions.not_offered"))
    ));
    let place = json!({"line1": "Rua da Prata 8", "locality": "Lisboa", "country": "PT"});
    let placed = ana
        .update_record(
            VISIT,
            &back.public_id,
            back.version,
            &body(json!({field("address"): place})),
            context(),
        )
        .await
        .expect("an address");
    let on_the_way = run_action(ana, &placed, "on_my_way", json!({}))
        .await
        .expect("on my way again");
    let to = next_card_journey(ana, plugins)
        .await
        .and_then(|journey| journey.to)
        .expect("where to");
    assert_eq!(to["line1"], json!("Rua da Prata 8"));
    // A member who may not read the address is told of no journey, and one
    // who may not set the status is not offered to take it back.
    for (guard, shown) in [("read", false), ("write", true)] {
        let mut guarded = field_service();
        let permission = format!("platform.fieldservice.visit_guard.{guard}");
        guarded.permissions.push(plugin_contract::PermissionDecl {
            id: permission.clone(),
            description: "Guarded".into(),
        });
        let named = if guard == "read" { "address" } else { "status" };
        let guarded_field = guarded
            .objects
            .iter_mut()
            .find(|object| object.name == "visit")
            .and_then(|object| object.fields.iter_mut().find(|field| field.name == named))
            .expect("field");
        if guard == "read" {
            guarded_field.read_permission = Some(permission);
        } else {
            guarded_field.write_permission = Some(permission);
        }
        installer
            .install_plugin_objects(&guarded, context())
            .await
            .expect("guarded");
        let journey = next_card_journey(ana, plugins).await;
        assert_eq!(journey.is_some(), shown, "{guard}");
        assert!(journey.is_none_or(|journey| journey.undo.is_none()));
    }
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("as shipped");
    assert!(matches!(
        run_action(ana, &on_the_way, "on_my_way", json!({})).await,
        Err(ObjectError::Conflict("quick_actions.not_offered"))
    ));

    // --- Started: the checklist and Done ------------------------------------
    let started = run_action(ana, &on_the_way, "start", json!({}))
        .await
        .expect("started");
    assert_eq!(value(&started, "status"), Some(&json!("in_progress")));
    assert!(
        value(&started, "started_at").is_some(),
        "started at is noted"
    );
    let (record, offered, checklist) = next_card(ana, plugins).await;
    assert_eq!(
        record.and_then(|(_, version)| version),
        Some(started.version)
    );
    assert_eq!(offered, ["done"]);
    assert_eq!(
        checklist,
        Some(vec![
            ("Check the boiler".to_owned(), false, true, true),
            ("Tidy up".to_owned(), false, false, true),
        ])
    );
    // The workspace's own actions do not crowd Done out.
    assert_eq!(
        next_card_detail(ana, plugins).await.0,
        [("done".to_owned(), vec![field("completion_notes")])]
    );
    // A required item someone else keeps, which Ana cannot see, holds the
    // visit open too: the rule counts every item.
    let hidden = dispatcher
        .create_record(
            CHECKLIST_ITEM,
            &body(json!({
                "name": "Office sign-off",
                field("visit"): visit.public_id,
                field("position"): 3,
                field("required"): true,
            })),
            context(),
        )
        .await
        .expect("the office's item");
    assert_eq!(
        next_card(ana, plugins).await.2.map(|items| items.len()),
        Some(2),
        "Ana's card lists only the items she can read"
    );
    // Not done while a required item is not.
    let refused = run_action(
        ana,
        &started,
        "done",
        json!({field("completion_notes"): "All good"}),
    )
    .await;
    let Err(ObjectError::Validation(issues)) = refused else {
        panic!("refused: {refused:?}")
    };
    assert_eq!(issues[0].field, STATUS);
    assert_eq!(issues[0].code, "records.validation_rule");
    assert_eq!(
        issues[0].detail,
        "Tick every required checklist item before marking the visit done."
    );
    // Ticked as the member, it is.
    ana.update_record(
        CHECKLIST_ITEM,
        &items[0].public_id,
        items[0].version,
        &body(json!({field("done"): true})),
        context(),
    )
    .await
    .expect("ticked");
    let (_, _, checklist) = next_card(ana, plugins).await;
    assert_eq!(
        checklist.map(|items| items[0].1),
        Some(true),
        "the card shows the tick"
    );
    assert_eq!(
        refusals(
            run_action(
                ana,
                &started,
                "done",
                json!({field("completion_notes"): "All good"}),
            )
            .await
        ),
        ["records.validation_rule"],
        "the item Ana cannot see still holds the visit open"
    );
    // So does it for a member who may not write the notes, whose Done asks
    // for nothing: a confirmed Done with no fields is refused all the same.
    installer
        .install_plugin_objects(
            &field_service_guarding(&[(
                "completion_notes",
                "platform.fieldservice.visit_notes.write",
            )]),
            context(),
        )
        .await
        .expect("notes guarded");
    assert_eq!(
        next_card_detail(ana, plugins).await.0,
        [("done".to_owned(), Vec::<String>::new())],
        "Done asks Ana for nothing"
    );
    assert_eq!(
        refusals(run_action(ana, &started, "done", json!({})).await),
        ["records.validation_rule"],
        "an open required item blocks a Done that asks for nothing"
    );
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("notes unguarded");
    dispatcher
        .update_record(
            CHECKLIST_ITEM,
            &hidden.public_id,
            hidden.version,
            &body(json!({field("done"): true})),
            context(),
        )
        .await
        .expect("the office ticks theirs");

    // A member who may not change the status is offered none of the actions
    // and runs none; one who may change it but not the notes runs Done
    // without them.
    let guarded = field_service_guarding(&[
        ("status", "platform.fieldservice.visit_status.write"),
        (
            "completion_notes",
            "platform.fieldservice.visit_notes.write",
        ),
    ]);
    installer
        .install_plugin_objects(&guarded, context())
        .await
        .expect("guarded");
    assert!(next_card_detail(ana, plugins).await.0.is_empty());
    assert!(
        run_action(ana, &started, "done", json!({})).await.is_err(),
        "the status is guarded"
    );
    let ana_status = service(
        store,
        caller(
            tenant,
            ana_id,
            &["platform.fieldservice.visit_status.write"],
            &[ana_role],
        ),
    );
    assert_eq!(
        next_card_detail(&ana_status, plugins).await.0,
        [("done".to_owned(), Vec::<String>::new())],
        "Done stays, without the notes Ana may not write"
    );
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("unguarded");
    // The card asks only for text: an action asking for a date-time, or any
    // other field it has no control for, is not offered on it (the record
    // page has it).
    for asked in ["finished_at", "address"] {
        let mut typed = field_service();
        let visit = typed
            .objects
            .iter_mut()
            .find(|object| object.name == "visit")
            .expect("visit");
        visit
            .quick_actions
            .iter_mut()
            .find(|action| action.name == "done")
            .expect("done")
            .fields
            .push(asked.into());
        installer
            .install_plugin_objects(&typed, context())
            .await
            .expect("done asks for more");
        assert!(
            next_card_detail(ana, plugins).await.0.is_empty(),
            "done asking for {asked} is not on the card"
        );
    }
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("as shipped");
    let done = run_action(
        ana,
        &started,
        "done",
        json!({field("completion_notes"): "All good"}),
    )
    .await
    .expect("done");
    assert_eq!(value(&done, "status"), Some(&json!("done")));
    assert_eq!(value(&done, "completion_notes"), Some(&json!("All good")));
    assert!(
        value(&done, "finished_at").is_some(),
        "finished at is noted"
    );
    // The card moves on: no visit left today.
    let (record, offered, _) = next_card(ana, plugins).await;
    assert_eq!(record, None);
    assert!(offered.is_empty());
    // Unticking a required item, or adding one, after Done does not reopen
    // the visit: the rule checks the moment it is marked done.
    let ticked = ana
        .get_record(CHECKLIST_ITEM, &items[0].public_id, false)
        .await
        .expect("item");
    ana.update_record(
        CHECKLIST_ITEM,
        &ticked.public_id,
        ticked.version,
        &body(json!({field("done"): false})),
        context(),
    )
    .await
    .expect("unticked after done");
    ana.create_record(
        CHECKLIST_ITEM,
        &body(json!({
            "name": "Late addition",
            field("visit"): visit.public_id,
            field("required"): true,
        })),
        context(),
    )
    .await
    .expect("added after done");
    let still = ana
        .get_record(VISIT, &visit.public_id, false)
        .await
        .expect("visit");
    assert_eq!(value(&still, "status"), Some(&json!("done")));
    // Nor does anything else: a done visit keeps its status however it is
    // saved, by its member or the office, alone or as a device pushes it.
    for (who, member) in [("Ana", ana), ("the office", office)] {
        assert_eq!(
            refusals(
                member
                    .update_record(
                        VISIT,
                        &still.public_id,
                        still.version,
                        &body(json!({field("status"): "scheduled"})),
                        context(),
                    )
                    .await
            ),
            ["records.validation_rule"],
            "{who} cannot reopen a done visit"
        );
    }
    for all_or_none in [true, false] {
        let answers = ana
            .composite(
                &serde_json::from_value(json!({"all_or_none": all_or_none, "operations": [
                    {"method": "update", "reference": "main", "object": VISIT,
                     "id": still.public_id, "expected_version": still.version,
                     "values": {field("status"): "in_progress"}},
                ]}))
                .expect("a composite"),
                context(),
            )
            .await
            .expect("answered");
        assert!(
            matches!(
                answers.as_slice(),
                [(_, CompositeOutcome::Failed(error))] if codes(error) == ["records.validation_rule"]
            ),
            "a done visit stays done through the composite route ({all_or_none}): {answers:?}"
        );
    }
    // A change that leaves the status alone still saves.
    let still = ana
        .update_record(
            VISIT,
            &still.public_id,
            still.version,
            &body(json!({field("completion_notes"): "All good, and tidied"})),
            context(),
        )
        .await
        .expect("a note after done");
    assert_eq!(value(&still, "status"), Some(&json!("done")));
    for extra in extras {
        office
            .delete_quick_action(VISIT, &extra.name, extra.version, context())
            .await
            .expect("workspace action deleted");
    }

    // --- Visits with more items than one save counts ------------------------
    // The cap is on the items the rule counts, not on every item: a visit
    // with thousands of items of which none holds it open is done as usual.
    let mut busy = Vec::new();
    for name in ["Busy visit", "Quiet visit"] {
        let visit = ana
            .create_record(
                VISIT,
                &body(json!({
                    "name": name,
                    field("job"): job.public_id,
                    SCHEDULED_START: now.to_rfc3339(),
                    SCHEDULED_END: (now + chrono::Duration::hours(2)).to_rfc3339(),
                })),
                context(),
            )
            .await
            .expect("a visit");
        busy.push(
            run_action(ana, &visit, "start", json!({}))
                .await
                .expect("started"),
        );
    }
    let [busy, quiet] = [busy[0].clone(), busy[1].clone()];
    for position in 0..=rules::RELATED_COUNT_MAX {
        for (visit, required) in [(&busy, true), (&quiet, false)] {
            dispatcher
                .create_record(
                    CHECKLIST_ITEM,
                    &body(json!({
                        "name": format!("Step {position}"),
                        field("visit"): visit.public_id,
                        field("required"): required,
                    })),
                    context(),
                )
                .await
                .expect("an item");
        }
    }
    let quiet_done = run_action(ana, &quiet, "done", json!({}))
        .await
        .expect("none of its items holds it open");
    assert_eq!(value(&quiet_done, "status"), Some(&json!("done")));
    // A save that leaves the status alone never reaches the count, so it
    // reads none of them and goes through.
    let noted = ana
        .update_record(
            VISIT,
            &busy.public_id,
            busy.version,
            &body(json!({field("completion_notes"): "Halfway"})),
            context(),
        )
        .await
        .expect("a note, with no count");
    // Done reaches it, and more items hold it open than one save counts:
    // refused, with a message that names no rule.
    let refused = run_action(ana, &noted, "done", json!({})).await;
    let error = refused.expect_err("too many to count");
    assert_eq!(codes(&error), [rules::RULE_COUNTS_TOO_MANY]);
    assert!(
        !format!("{error:?}").contains("required_checklist_done"),
        "{error:?}"
    );

    // --- An archived visit ---------------------------------------------------
    // Archiving changes no values and does not stop the work: an archived
    // visit's actions run as on any other, from the statuses before them.
    let archived = office
        .archive_record(VISIT, &noted.public_id, noted.version, context())
        .await
        .expect("archived");
    assert!(matches!(
        run_action(ana, &archived, "on_my_way", json!({})).await,
        Err(ObjectError::Conflict("quick_actions.not_offered"))
    ));

    // Each step is in the visit's history, as Ana's, made by its action.
    let history = ana
        .record_history(VISIT, &done.public_id, None, None)
        .await
        .expect("history")
        .0
        .entries;
    for action in ["on_my_way", "start", "done"] {
        assert!(
            history.iter().any(|entry| {
                entry.field.as_deref() == Some(STATUS)
                    && entry.source == Some(MutationSource::quick_action(action))
            }),
            "{action} in {history:?}"
        );
    }
    report
}

async fn move_to(
    engine: &ObjectService,
    object: &str,
    record: &Record,
    status: &str,
) -> Result<Record, ObjectError> {
    engine
        .update_record(
            object,
            &record.public_id,
            record.version,
            &body(json!({STATUS: status})),
            context(),
        )
        .await
}

/// What the store tests check against their own audit tables.
#[derive(Debug, Default)]
pub struct Report {
    /// Workspace actions and rules renamed for the plugin's of their name,
    /// each audited once.
    pub renamed: i64,
    /// Plugin validation rules the engine skipped, each audited once.
    pub skipped: i64,
    /// Starting automations installed under a free name, each audited once.
    pub renamed_automations: i64,
    /// Starting automations the engine skipped, each audited once.
    pub skipped_automations: i64,
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) -> Report {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );

    // --- Install: four objects, on their paths and sharing models ----------
    // First as 0.1.6 shipped, then upgraded to this version.
    let earlier = Manifest::parse_toml(include_str!("fixtures/field-service-0.1.6.toml"))
        .expect("the 0.1.6 manifest parses");
    assert_eq!(earlier.version.to_string(), "0.1.6");
    let installed = installer
        .install_plugin_objects(&earlier, context())
        .await
        .expect("install 0.1.6");
    assert_eq!(
        installed.created_objects,
        vec![REQUEST, JOB, VISIT, CHECKLIST_ITEM]
    );
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let shipped = office.quick_actions(VISIT).await.expect("0.1.6 actions");
    assert!(shipped.iter().all(|action| !action.confirm));
    let upgraded = installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("upgrade to this version");
    assert!(upgraded.created_objects.is_empty());
    assert!(upgraded.skipped.is_empty() && upgraded.renamed.is_empty());
    let actions = office.quick_actions(VISIT).await.expect("actions");
    assert_eq!(actions.len(), shipped.len() + 1);
    for action in &actions {
        let Some(before) = shipped.iter().find(|earlier| earlier.name == action.name) else {
            // The one that takes a journey back came later.
            assert_eq!(action.name, "not_going");
            assert!(action.confirm);
            continue;
        };
        assert_eq!(
            action.id, before.id,
            "{} kept, changed in place",
            action.name
        );
        assert_eq!(action.confirm, action.name == "done", "{}", action.name);
        assert_eq!(
            action.message.is_some(),
            action.name == "on_my_way",
            "{} prepares a message after the upgrade",
            action.name
        );
    }
    assert!(office
        .validation_rules(VISIT)
        .await
        .expect("rules")
        .iter()
        .any(|rule| rule.name == "done_stays_done"));
    for (object, sharing, path) in [
        (REQUEST, SharingModel::Read, Some(STATUS)),
        (JOB, SharingModel::Read, Some(STATUS)),
        (VISIT, SharingModel::Private, Some(STATUS)),
        (CHECKLIST_ITEM, SharingModel::Private, None),
    ] {
        let (described, _) = office.describe(object).await.expect("described");
        assert_eq!(described.sharing_model, sharing, "{object}");
        assert_eq!(described.path_field.as_deref(), path, "{object}");
        assert_eq!(described.owner_plugin.as_deref(), Some(PLUGIN), "{object}");
    }
    // Visits are scheduled by their start and end (ADR 0041 §4), so lists
    // offer Reschedule for them; the other objects are not on a calendar.
    for object in [REQUEST, JOB, CHECKLIST_ITEM] {
        let (described, _) = office.describe(object).await.expect("described");
        assert_eq!(described.calendar_start, None, "{object}");
        assert_eq!(described.calendar_end, None, "{object}");
    }
    let (visit, _) = office.describe(VISIT).await.expect("visit");
    assert_eq!(visit.calendar_start.as_deref(), Some(SCHEDULED_START));
    assert_eq!(visit.calendar_end.as_deref(), Some(SCHEDULED_END));
    // Replica definitions carry them, so a phone offers the same Reschedule.
    let remote = RemoteObject::from_definition(&visit, AccessFlags::default(), None);
    assert_eq!(remote.calendar_start.as_deref(), Some(SCHEDULED_START));
    assert_eq!(remote.calendar_end.as_deref(), Some(SCHEDULED_END));
    let outcomes: Vec<_> = visit
        .field(STATUS)
        .expect("status")
        .options
        .iter()
        .map(|option| (option.value.as_str(), option.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [
            ("scheduled", OptionOutcome::Open),
            ("on_the_way", OptionOutcome::Open),
            ("in_progress", OptionOutcome::Open),
            ("done", OptionOutcome::Positive),
            ("cancelled", OptionOutcome::Negative),
        ]
    );
    let start = visit.field(&field("scheduled_start")).expect("start");
    assert_eq!(start.field_type, FieldType::DateTime);
    assert!(start.required && start.indexed);
    assert_eq!(
        visit.field(&field("address")).expect("address").field_type,
        FieldType::Address
    );
    let mut automations: Vec<_> = office
        .automations(VISIT)
        .await
        .expect("automations")
        .into_iter()
        .map(|automation| (automation.name, automation.active))
        .collect();
    automations.sort();
    assert_eq!(
        automations,
        [
            ("finished_at_on_done".to_owned(), true),
            // Its field came with the upgrade, and so it did too.
            ("set_off_at_on_the_way".to_owned(), true),
            ("started_at_on_start".to_owned(), true)
        ]
    );

    // --- A request comes in, is assessed and converted ---------------------
    let address = json!({"line1": "Rua Augusta 100", "locality": "Lisboa",
                         "postcode": "1100-053", "country": "PT"});
    let request = office
        .create_record(
            REQUEST,
            &body(json!({
                "name": "Boiler makes a noise",
                field("client_name"): "Maria Silva",
                field("client_phone"): "+351 912 345 678",
                field("address"): address,
                field("source"): "phone",
                field("preferred_date"): "2027-01-12",
                field("preferred_time"): "morning",
            })),
            context(),
        )
        .await
        .expect("a request");
    assert!(
        request.public_id.starts_with("req"),
        "{}",
        request.public_id
    );
    assert_eq!(value(&request, "status"), Some(&json!("new")));
    assert_eq!(value(&request, "converted_at"), None);
    // A preferred date is a date, with a time of day from the list.
    assert_eq!(
        value(&request, "preferred_date"),
        Some(&json!("2027-01-12"))
    );
    assert_eq!(value(&request, "preferred_time"), Some(&json!("morning")));
    let refused = move_to(&office, REQUEST, &request, "quoted")
        .await
        .expect_err("only the path's values");
    assert!(!codes(&refused).is_empty(), "{refused:?}");
    let assessing = move_to(&office, REQUEST, &request, "assessing")
        .await
        .expect("assessing");

    // --- The job, made from the request --------------------------------------
    let job = office
        .create_record(
            JOB,
            &body(json!({
                "name": "Boiler service",
                field("client_name"): "Maria Silva",
                field("client_phone"): "+351 912 345 678",
                field("site_address"): address,
                field("description"): "Annual service and the noise",
                field("instructions"): "Ring the bell twice",
            })),
            context(),
        )
        .await
        .expect("a job");
    assert!(job.public_id.starts_with("job"), "{}", job.public_id);
    assert_eq!(value(&job, "status"), Some(&json!("unscheduled")));
    let converted = office
        .update_record(
            REQUEST,
            &assessing.public_id,
            assessing.version,
            &body(json!({STATUS: "converted", field("converted_job"): job.public_id})),
            context(),
        )
        .await
        .expect("converted");
    assert_eq!(
        value(&converted, "converted_job"),
        Some(&json!(job.public_id))
    );
    let converted_at = value(&converted, "converted_at")
        .cloned()
        .expect("the automation notes when it was converted");
    let edited = office
        .update_record(
            REQUEST,
            &converted.public_id,
            converted.version,
            &body(json!({field("description"): "Noise from the boiler"})),
            context(),
        )
        .await
        .expect("an edit");
    assert_eq!(
        value(&edited, "converted_at"),
        Some(&converted_at),
        "noted once"
    );

    // --- Visits: a technician's, kept private to them ----------------------
    let technician_role = Uuid::now_v7();
    let office_role = Uuid::now_v7();
    let read_only = AccessFlags {
        read: true,
        ..AccessFlags::default()
    };
    let own = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for (object, access) in [
        (REQUEST, read_only),
        (JOB, read_only),
        (VISIT, own),
        (CHECKLIST_ITEM, own),
    ] {
        office
            .set_object_permission(object, technician_role, access, context())
            .await
            .expect("technician access");
        office
            .set_object_permission(
                object,
                office_role,
                AccessFlags {
                    delete: true,
                    view_all: true,
                    modify_all: true,
                    ..own
                },
                context(),
            )
            .await
            .expect("office access");
    }
    let ana_id = Uuid::now_v7();
    let ana = service(&store, caller(tenant, ana_id, &[], &[technician_role]));
    let ben_id = Uuid::now_v7();
    let ben = service(&store, caller(tenant, ben_id, &[], &[technician_role]));
    let dispatcher = service(&store, caller(tenant, Uuid::now_v7(), &[], &[office_role]));

    // --- The Jobs app (ADR 0041 §6), resolved as each member ---------------
    let manifest = field_service();
    let plugins: [&Manifest; 1] = [&manifest];
    let item_ids = |apps: &[ResolvedApp]| -> Vec<(String, Vec<String>)> {
        apps.iter()
            .map(|app| {
                (
                    app.id.clone(),
                    app.items.iter().map(|item| item.id.clone()).collect(),
                )
            })
            .collect()
    };
    let every_item = vec![
        "objects.platform.fieldservice:request".to_owned(),
        "objects.platform.fieldservice:job".to_owned(),
        "objects.platform.fieldservice:visit".to_owned(),
        "objects.platform.fieldservice:visit.calendar".to_owned(),
    ];
    let apps = ana.resolve_apps(&plugins, true).await.expect("apps");
    assert_eq!(
        item_ids(&apps),
        [("platform.fieldservice:jobs".to_owned(), every_item.clone())]
    );
    assert_eq!(apps[0].label, "Jobs");
    assert_eq!(apps[0].icon, "jobs");
    assert_eq!(
        apps[0].items[3].route,
        "/o/platform.fieldservice:visit?view=calendar"
    );
    assert_eq!(
        item_ids(&dispatcher.resolve_apps(&plugins, true).await.expect("apps")),
        [("platform.fieldservice:jobs".to_owned(), every_item)]
    );
    // Its Today cards (ADR 0041 §5), the next visit first, each answered
    // as the member.
    let card_ids = |apps: &[ResolvedApp]| -> Vec<String> {
        apps.iter()
            .flat_map(|app| app.cards.iter().map(|card| card.id.clone()))
            .collect()
    };
    assert_eq!(
        card_ids(&apps),
        [
            "platform.fieldservice:next_visit",
            "platform.fieldservice:done_today",
            "platform.fieldservice:todays_visits",
            "platform.fieldservice:requests_to_assess",
            "platform.fieldservice:unscheduled_jobs",
        ]
    );
    // The plugin's reports are not added yet, so the unscheduled jobs card
    // is offered with no heading link rather than one to a missing report.
    assert_eq!(apps[0].cards[4].route, None);
    assert_eq!(
        apps[0].cards[0].route.as_deref(),
        Some("/o/platform.fieldservice:visit?view=calendar")
    );
    for card in card_ids(&apps) {
        ana.answer_dashboard_card(&plugins, &card, true)
            .await
            .unwrap_or_else(|error| panic!("{card}: {error:?}"));
    }
    // Done today compares with yesterday, counted as the member too.
    let done = ana
        .answer_dashboard_card(&plugins, "platform.fieldservice:done_today", true)
        .await
        .expect("done today");
    assert_eq!(
        serde_json::to_value(&done).expect("json")["compare"],
        json!({"label": "yesterday", "count": 0})
    );
    // A member who reads only visits sees visits and the schedule.
    let visits_role = Uuid::now_v7();
    office
        .set_object_permission(VISIT, visits_role, read_only, context())
        .await
        .expect("visits only");
    let visits_only = service(&store, caller(tenant, Uuid::now_v7(), &[], &[visits_role]));
    assert_eq!(
        item_ids(
            &visits_only
                .resolve_apps(&plugins, true)
                .await
                .expect("apps")
        ),
        [(
            "platform.fieldservice:jobs".to_owned(),
            vec![
                "objects.platform.fieldservice:visit".to_owned(),
                "objects.platform.fieldservice:visit.calendar".to_owned(),
            ]
        )]
    );
    assert_eq!(
        card_ids(
            &visits_only
                .resolve_apps(&plugins, true)
                .await
                .expect("apps")
        ),
        [
            "platform.fieldservice:next_visit",
            "platform.fieldservice:done_today",
            "platform.fieldservice:todays_visits",
        ],
        "only the cards over visits"
    );
    // A member who reads none of them is not offered the app.
    let nobody = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));
    assert!(nobody
        .resolve_apps(&plugins, true)
        .await
        .expect("apps")
        .is_empty());

    let refused = ana
        .create_record(VISIT, &body(json!({"name": "First visit"})), context())
        .await
        .expect_err("a visit needs its job and start");
    let missing = codes(&refused);
    assert!(!missing.is_empty(), "{refused:?}");
    let refused = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "First visit",
                field("job"): job.public_id,
                field("scheduled_start"): "2026-12-09T09:00:00Z",
                field("address"): {"line1": "Rua Augusta 100", "latitude": 38.7},
            })),
            context(),
        )
        .await
        .expect_err("a latitude without a longitude");
    assert!(
        codes(&refused).contains(&"records.address_coordinates_invalid"),
        "{refused:?}"
    );
    let anas = ana
        .create_record(
            VISIT,
            &body(json!({
                "name": "First visit",
                field("job"): job.public_id,
                field("scheduled_start"): "2026-12-09T09:00:00Z",
                field("scheduled_end"): "2026-12-09T11:00:00Z",
                field("address"): address,
            })),
            context(),
        )
        .await
        .expect("Ana's visit");
    assert!(anas.public_id.starts_with("vis"), "{}", anas.public_id);
    assert_eq!(
        anas.owner_id,
        Some(ana_id),
        "the owner is the assigned member"
    );
    assert_eq!(value(&anas, "status"), Some(&json!("scheduled")));
    assert!(
        matches!(
            ben.get_record(VISIT, &anas.public_id, false).await,
            Err(ObjectError::NotFound)
        ),
        "another technician does not see Ana's visit"
    );
    dispatcher
        .get_record(VISIT, &anas.public_id, false)
        .await
        .expect("the office views every visit");
    // A technician reads jobs but does not change them.
    ana.get_record(JOB, &job.public_id, false)
        .await
        .expect("a technician reads the job");
    assert!(matches!(
        move_to(&ana, JOB, &job, "scheduled").await,
        Err(ObjectError::PermissionDenied)
    ));

    // The office schedules a visit and assigns it to Ben: an owner change.
    let bens = dispatcher
        .create_record(
            VISIT,
            &body(json!({
                "name": "Follow-up visit",
                field("job"): job.public_id,
                field("scheduled_start"): "2026-12-10T14:00:00Z",
            })),
            context(),
        )
        .await
        .expect("a visit the office makes");
    let bens = dispatcher
        .change_owner(VISIT, &bens.public_id, ben_id, bens.version, context())
        .await
        .expect("assigned to Ben");
    ben.get_record(VISIT, &bens.public_id, false)
        .await
        .expect("Ben sees the visit assigned to him");
    assert!(matches!(
        ana.get_record(VISIT, &bens.public_id, false).await,
        Err(ObjectError::NotFound)
    ));
    // The calendar asks for visits that start in its days or are still
    // going when they start, so the scheduled end is indexed.
    let calendar = |from: &str, to: &str| {
        format!(
            "SELECT name, version, {SCHEDULED_END} AS calendar_end_value, {SCHEDULED_START} AS calendar_value FROM {VISIT} \
             WHERE ({SCHEDULED_START} >= {from} OR {SCHEDULED_END} > {from}) AND {SCHEDULED_START} < {to} ORDER BY {SCHEDULED_START} ASC"
        )
    };
    for (from, to, expected) in [
        (
            "2026-12-09T10:00:00Z",
            "2026-12-11T00:00:00Z",
            vec!["First visit", "Follow-up visit"],
        ),
        (
            "2026-12-09T11:00:00Z",
            "2026-12-11T00:00:00Z",
            vec!["Follow-up visit"],
        ),
        ("2026-12-09T00:00:00Z", "2026-12-09T09:00:00Z", vec![]),
    ] {
        let found = dispatcher
            .query(QueryRequest {
                q: calendar(from, to),
                ..QueryRequest::default()
            })
            .await
            .unwrap_or_else(|error| panic!("{from}: {error:?}"));
        let names: Vec<&str> = found
            .rows
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert_eq!(names, expected, "{from} to {to}");
    }

    let job = move_to(&office, JOB, &job, "scheduled")
        .await
        .expect("the job is scheduled");

    // --- The checklist, on Ana's visit -------------------------------------
    for (position, label) in [(1, "Check the pressure"), (2, "Bleed the radiators")] {
        let item = ana
            .create_record(
                CHECKLIST_ITEM,
                &body(json!({
                    "name": label,
                    field("visit"): anas.public_id,
                    field("position"): position,
                })),
                context(),
            )
            .await
            .expect("a checklist item");
        assert!(item.public_id.starts_with("chk"), "{}", item.public_id);
        let done = ana
            .update_record(
                CHECKLIST_ITEM,
                &item.public_id,
                item.version,
                &body(json!({field("done"): true, field("note"): "Fine"})),
                context(),
            )
            .await
            .expect("ticked");
        assert_eq!(value(&done, "done"), Some(&json!(true)));
        assert!(matches!(
            ben.get_record(CHECKLIST_ITEM, &item.public_id, false).await,
            Err(ObjectError::NotFound)
        ));
    }
    assert!(
        ben.create_record(
            CHECKLIST_ITEM,
            &body(json!({"name": "Not his", field("visit"): anas.public_id})),
            context(),
        )
        .await
        .is_err(),
        "no checklist item on a visit Ben cannot see"
    );
    assert!(
        office
            .delete_record(JOB, &job.public_id, job.version, context())
            .await
            .is_err(),
        "a job with visits is not deleted from under them"
    );

    // --- Ana's visit along its path, with its times noted ------------------
    let on_the_way = move_to(&ana, VISIT, &anas, "on_the_way")
        .await
        .expect("on the way");
    assert_eq!(value(&on_the_way, "started_at"), None);
    let first = value(&on_the_way, "set_off_at")
        .cloned()
        .expect("when she set off is noted");
    // Another edit on the way keeps it.
    let noted = ana
        .update_record(
            VISIT,
            &on_the_way.public_id,
            on_the_way.version,
            &body(json!({field("completion_notes"): "Bring the ladder"})),
            context(),
        )
        .await
        .expect("a note");
    assert_eq!(value(&noted, "set_off_at"), Some(&first));
    // Put back, she is not on the way to it: the time goes, and setting off
    // again notes the new one.
    let back = move_to(&ana, VISIT, &noted, "scheduled")
        .await
        .expect("put back");
    assert_eq!(value(&back, "set_off_at"), None);
    // Times are noted to the second.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let on_the_way = move_to(&ana, VISIT, &back, "on_the_way")
        .await
        .expect("on the way again");
    let set_off_at = value(&on_the_way, "set_off_at")
        .cloned()
        .expect("the new time");
    assert_ne!(set_off_at, first);
    let started = move_to(&ana, VISIT, &on_the_way, "in_progress")
        .await
        .expect("started");
    let started_at = value(&started, "started_at")
        .cloned()
        .expect("started at is noted");
    let finished = ana
        .update_record(
            VISIT,
            &started.public_id,
            started.version,
            &body(json!({STATUS: "done", field("completion_notes"): "Serviced; noise was a loose panel"})),
            context(),
        )
        .await
        .expect("done");
    assert_eq!(value(&finished, "started_at"), Some(&started_at));
    assert_eq!(value(&finished, "set_off_at"), Some(&set_off_at));
    assert!(
        value(&finished, "finished_at").is_some(),
        "finished at is noted"
    );
    let job = move_to(&office, JOB, &job, "done").await.expect("job done");
    assert!(
        value(&job, "completed_at").is_some(),
        "completed at is noted"
    );
    // A time the member gives stands, as long as the visit finishes after
    // it starts.
    let refused = ana
        .update_record(
            VISIT,
            &finished.public_id,
            finished.version,
            &body(json!({field("finished_at"): "2026-12-09T10:45:00Z"})),
            context(),
        )
        .await;
    assert_eq!(
        refusals(refused),
        ["records.validation_rule"],
        "finished before it started"
    );
    let given = ana
        .update_record(
            VISIT,
            &finished.public_id,
            finished.version,
            &body(json!({
                field("started_at"): "2026-12-09T09:30:00Z",
                field("finished_at"): "2026-12-09T10:45:00Z",
            })),
            context(),
        )
        .await
        .expect("a corrected time");
    let given_at = value(&given, "finished_at")
        .and_then(Value::as_str)
        .expect("finished at");
    assert!(given_at.starts_with("2026-12-09T10:45:00"), "{given_at}");

    let audited = my_day(
        &store,
        tenant,
        &office,
        (&ana, ana_id, technician_role),
        &dispatcher,
        &plugins,
        &job,
    )
    .await;

    // --- Reports, as their viewer ------------------------------------------
    let added = installer
        .put_plugin_reports(&field_service(), context())
        .await
        .expect("the plugin's reports");
    assert!(added.skipped.is_empty(), "{:?}", added.skipped);
    assert_eq!(
        added.created,
        [
            "visits_by_status_this_week",
            "jobs_done_this_month",
            "requests_by_source",
            "unscheduled_jobs"
        ]
    );
    let reports = office.list_reports().await.expect("reports");
    assert_eq!(reports.len(), 4);
    for report in &reports {
        assert_eq!(report.owner_plugin.as_deref(), Some(PLUGIN));
        for viewer in [&office, &ana] {
            viewer
                .run_report(report.id, None, None)
                .await
                .unwrap_or_else(|error| panic!("{} runs: {error:?}", report.name));
        }
    }
    let report = |name: &str| {
        reports
            .iter()
            .find(|report| report.plugin_report.as_deref() == Some(name))
            .map(|report| report.id)
            .expect("report")
    };
    let (_, done) = office
        .run_report(report("jobs_done_this_month"), None, None)
        .await
        .expect("jobs done");
    assert_eq!(
        done.rows[0].get("jobs").and_then(Value::as_f64),
        Some(1.0),
        "{:?}",
        done.rows
    );
    let (_, sources) = office
        .run_report(report("requests_by_source"), None, None)
        .await
        .expect("by source");
    assert_eq!(sources.rows.len(), 1, "{:?}", sources.rows);
    assert_eq!(sources.rows[0].get(&field("source")), Some(&json!("phone")));

    // --- New request before Contacts' people are in service ----------------
    // (ADR 0046 §10 slice 2.) Contacts' people and organisations are not in
    // service, so the customer and place steps ask the request's fallback
    // fields.
    let manifest = field_service();
    let new_request = guided_create(&office, &manifest, "new_request").await;
    assert_eq!(new_request.id, "platform.fieldservice:new_request");
    assert_eq!(new_request.label, "New request");
    assert_eq!(new_request.object, REQUEST);
    let work = (
        "work",
        "fields",
        false,
        vec![
            "name".to_owned(),
            field("description"),
            field("preferred_date"),
            field("preferred_time"),
            field("source"),
        ],
    );
    let fallback_customer = (
        "customer",
        "fields",
        true,
        vec![field("client_name"), field("client_phone")],
    );
    let fallback_place = ("property", "fields", true, vec![field("address")]);
    let review = ("review", "review", false, vec![]);
    assert_eq!(
        step_shapes(&new_request),
        vec![
            fallback_customer.clone(),
            fallback_place.clone(),
            work.clone(),
            review.clone(),
        ]
    );
    assert!(new_request.steps.iter().all(|step| step.sets.is_empty()));
    // New job asks the same way: the job's own name, phone and site.
    let new_job = guided_create(&office, &manifest, "new_job").await;
    assert_eq!(new_job.label, "New job");
    assert_eq!(new_job.object, JOB);
    let job_work = (
        "work",
        "fields",
        false,
        vec![
            "name".to_owned(),
            field("description"),
            field("instructions"),
        ],
    );
    assert_eq!(
        step_shapes(&new_job),
        vec![
            fallback_customer.clone(),
            ("site", "fields", true, vec![field("site_address")]),
            job_work.clone(),
            (
                "first_visit",
                "optional_record",
                false,
                vec![
                    "name".to_owned(),
                    SCHEDULED_START.to_owned(),
                    SCHEDULED_END.to_owned()
                ]
            ),
            review.clone(),
        ]
    );
    // The first visit is made after the job and points at it.
    let first_visit = &new_job.steps[3];
    assert_eq!(first_visit.object.as_deref(), Some(VISIT));
    assert_eq!(
        first_visit.main_field.as_deref(),
        Some(field("job").as_str())
    );
    // As the wizard sends them: the job, then its visit linked to it.
    let made = office
        .composite(
            &serde_json::from_value(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "main", "object": JOB,
                 "values": {"name": "Fit radiators", field("client_name"): "Rita Lopes"}},
                {"method": "create", "reference": "r2", "object": VISIT,
                 "values": {"name": "First fix", field("job"): "@{main.id}",
                            SCHEDULED_START: "2027-01-04T09:00:00Z",
                            SCHEDULED_END: "2027-01-04T12:00:00Z"}},
            ]}))
            .expect("a composite"),
            context(),
        )
        .await
        .expect("made together");
    let done: Vec<&Record> = made
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            CompositeOutcome::Done { record, .. } => Some(record.as_ref()),
            _ => None,
        })
        .collect();
    let [radiators, first_fix] = done.as_slice() else {
        panic!("both made: {made:?}");
    };
    assert_eq!(value(first_fix, "job"), Some(&json!(radiators.public_id)));
    // New visit picks its job, or makes one, then asks when and where.
    let new_visit = guided_create(&office, &manifest, "new_visit").await;
    assert_eq!(new_visit.object, VISIT);
    assert_eq!(
        step_shapes(&new_visit),
        vec![
            ("job", "pick_or_create", false, vec![]),
            (
                "when",
                "fields",
                false,
                vec![SCHEDULED_START.to_owned(), SCHEDULED_END.to_owned()]
            ),
            (
                "visit",
                "fields",
                false,
                vec!["name".to_owned(), field("address")]
            ),
            review.clone(),
        ]
    );
    let pick_job = &new_visit.steps[0];
    assert_eq!(pick_job.objects, [JOB]);
    assert_eq!(pick_job.sets.len(), 1);
    assert_eq!(
        (
            pick_job.sets[0].field.as_str(),
            pick_job.sets[0].part.as_str()
        ),
        (field("job").as_str(), "id")
    );
    let new_job_option = &pick_job.create_options[0];
    assert_eq!(new_job_option.name, "new_job");
    assert_eq!(
        new_job_option.records[0].fields,
        [
            "name".to_owned(),
            field("client_name"),
            field("client_phone"),
            field("site_address"),
        ]
    );
    // New visit with a new job: the job and the visit together, as the
    // wizard sends them.
    let made = office
        .composite(
            &serde_json::from_value(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "r1", "object": JOB,
                 "values": {"name": "Replace boiler", field("client_name"): "Rui Costa"}},
                {"method": "create", "reference": "main", "object": VISIT,
                 "values": {"name": "Survey", field("job"): "@{r1.id}",
                            SCHEDULED_START: "2026-12-28T09:00:00Z",
                            SCHEDULED_END: "2026-12-28T10:00:00Z"}},
            ]}))
            .expect("a composite"),
            context(),
        )
        .await
        .expect("made together");
    let done: Vec<&Record> = made
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            CompositeOutcome::Done { record, .. } => Some(record.as_ref()),
            _ => None,
        })
        .collect();
    let [new_job_record, survey] = done.as_slice() else {
        panic!("both made: {made:?}");
    };
    assert_eq!(value(survey, "job"), Some(&json!(new_job_record.public_id)));
    assert_eq!(value(new_job_record, "status"), Some(&json!("unscheduled")));
    // Enabling reports the Contacts objects the workspace lacks, and goes on.
    assert_eq!(
        unresolved(&installer, &manifest).await,
        for_both(&[ORGANISATION, PERSON, "platform.contacts:property"])
    );

    // --- New request searches Contacts' people and organisations -----------
    // Interim (2026-12-21): until ADR 0045's accounts and contacts land, the
    // customer step picks or makes one of Contacts' people or organisations
    // and links it as the request's Customer.
    let contacts_installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, CONTACTS),
    );
    contacts_installer
        .install_plugin_objects(&super::contacts::contacts(), context())
        .await
        .expect("install Contacts");
    contacts_installer
        .resume_plugin_objects(CONTACTS, context())
        .await
        .expect("enable Contacts");
    // Installed but dormant until the workspace's cutover: still the
    // fallback, and only the property is missing now.
    let dormant = guided_create(&office, &manifest, "new_request").await;
    assert_eq!(step_shapes(&dormant)[0], fallback_customer);
    assert_eq!(
        unresolved(&installer, &manifest).await,
        for_both(&["platform.contacts:property"])
    );
    // The cutover wakes them, and the request's Customer takes them.
    let woken = contacts_installer
        .wake_plugin_objects(CONTACTS, &[PERSON, ORGANISATION], context())
        .await
        .expect("wake Contacts' objects");
    let mut job_joined: Vec<_> = woken
        .joined
        .iter()
        .filter(|entry| entry.object == JOB)
        .map(|entry| (entry.field.as_str(), entry.target.as_str()))
        .collect();
    job_joined.sort();
    assert_eq!(
        job_joined,
        [
            (field("customer").as_str(), ORGANISATION),
            (field("customer").as_str(), PERSON)
        ]
    );
    let mut joined: Vec<_> = woken
        .joined
        .iter()
        .filter(|entry| entry.object == REQUEST)
        .map(|entry| (entry.field.as_str(), entry.target.as_str()))
        .collect();
    joined.sort();
    let customer_field = field("customer");
    assert_eq!(
        joined,
        [
            (customer_field.as_str(), ORGANISATION),
            (customer_field.as_str(), PERSON)
        ]
    );
    let (described, _) = office.describe(REQUEST).await.expect("request");
    let customer = described.field(&customer_field).expect("customer");
    assert_eq!(customer.field_type, FieldType::RelatedTo);
    let mut targets = customer.reference_objects.clone();
    targets.sort();
    assert_eq!(targets, [ORGANISATION, PERSON]);

    let new_request = guided_create(&office, &manifest, "new_request").await;
    assert_eq!(
        step_shapes(&new_request),
        vec![
            ("customer", "pick_or_create", false, vec![]),
            fallback_place,
            work,
            review,
        ]
    );
    // New job's customer step takes them too.
    let new_job = guided_create(&office, &manifest, "new_job").await;
    assert_eq!(new_job.steps[0].kind, "pick_or_create");
    assert_eq!(new_job.steps[0].objects, [PERSON, ORGANISATION]);
    assert_eq!(
        new_job.steps[0].sets[0].field,
        field("customer"),
        "the job's Customer"
    );
    let customer_step = &new_request.steps[0];
    assert_eq!(customer_step.objects, [PERSON, ORGANISATION]);
    let options: Vec<_> = customer_step
        .create_options
        .iter()
        .map(|option| {
            (
                option.name.as_str(),
                option
                    .records
                    .iter()
                    .map(|record| (record.object.as_str(), record.fields.clone()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect();
    assert_eq!(
        options,
        [
            (
                "new_person",
                vec![(
                    PERSON,
                    vec![
                        "platform.contacts:first_name".to_owned(),
                        "platform.contacts:last_name".to_owned(),
                        "platform.contacts:telephone".to_owned(),
                        "platform.contacts:email".to_owned(),
                    ]
                )]
            ),
            (
                "new_organisation",
                vec![(
                    ORGANISATION,
                    vec![
                        "name".to_owned(),
                        "platform.contacts:telephone".to_owned(),
                        "platform.contacts:email".to_owned(),
                    ]
                )]
            ),
        ]
    );
    let sets: Vec<_> = customer_step
        .sets
        .iter()
        .map(|set| (set.field.as_str(), set.step.as_str(), set.part.as_str()))
        .collect();
    assert_eq!(sets, [(customer_field.as_str(), "customer", "id")]);

    // The member searches by name, as the wizard does, and finds the person
    // already kept; the request links them, and the text fields stay empty.
    let silva = office
        .create_record(
            PERSON,
            &body(json!({
                "platform.contacts:first_name": "Ana",
                "platform.contacts:last_name": "Silva",
                "platform.contacts:telephone": "+351 913 000 111",
            })),
            context(),
        )
        .await
        .expect("a person");
    office
        .create_record(
            PERSON,
            &body(json!({"platform.contacts:last_name": "Costa"})),
            context(),
        )
        .await
        .expect("another person");
    let search = |text: &str| ListRecords {
        limit: Some(5),
        search: Some(text.to_owned()),
        ..ListRecords::default()
    };
    for text in ["Ana", "silva", "ana sil"] {
        let found: Vec<_> = office
            .list_records(PERSON, search(text))
            .await
            .expect("searched")
            .records
            .into_iter()
            .map(|record| record.public_id)
            .collect();
        assert_eq!(found, [silva.public_id.as_str()], "{text}");
    }
    // The wizard's search matches names; global search, which matching
    // will use, also finds them by a part of their phone number.
    let by_phone: Vec<_> = office
        .search(SearchRequest {
            q: "913".into(),
            object: Some(PERSON.into()),
            limit: None,
        })
        .await
        .expect("global search")
        .into_iter()
        .flat_map(|group| group.records)
        .map(|hit| hit.public_id)
        .collect();
    assert_eq!(by_phone, [silva.public_id.as_str()]);
    let picked = office
        .create_record(
            REQUEST,
            &body(json!({
                "name": "Leaking tap",
                customer_field.as_str(): silva.public_id,
            })),
            context(),
        )
        .await
        .expect("a request for Ana");
    assert_eq!(value(&picked, "customer"), Some(&json!(silva.public_id)));
    assert_eq!(value(&picked, "client_name"), None);
    // An organisation can be the customer too.
    let acme = office
        .create_record(ORGANISATION, &body(json!({"name": "Acme"})), context())
        .await
        .expect("an organisation");
    let for_acme = office
        .create_record(
            REQUEST,
            &body(json!({"name": "Office heating", customer_field.as_str(): acme.public_id})),
            context(),
        )
        .await
        .expect("a request for Acme");
    assert_eq!(value(&for_acme, "customer"), Some(&json!(acme.public_id)));
    // New person makes the person and the request together, as the wizard
    // sends them: one composite, all or none.
    let made = office
        .composite(
            &serde_json::from_value(json!({"all_or_none": true, "operations": [
                {"method": "create", "reference": "r1", "object": PERSON,
                 "values": {"platform.contacts:first_name": "João",
                            "platform.contacts:last_name": "Pereira",
                            "platform.contacts:telephone": "+351 914 222 333"}},
                {"method": "create", "reference": "main", "object": REQUEST,
                 "values": {"name": "No hot water", customer_field.as_str(): "@{r1.id}"}},
            ]}))
            .expect("a composite"),
            context(),
        )
        .await
        .expect("made together");
    let done: Vec<&Record> = made
        .iter()
        .filter_map(|(_, outcome)| match outcome {
            CompositeOutcome::Done { record, .. } => Some(record.as_ref()),
            _ => None,
        })
        .collect();
    let [joao, linked] = done.as_slice() else {
        panic!("both made: {made:?}");
    };
    assert_eq!(joao.name, "João Pereira");
    assert_eq!(value(linked, "customer"), Some(&json!(joao.public_id)));
    // Requests kept before keep their client's name and phone.
    let kept = office
        .get_record(REQUEST, &request.public_id, false)
        .await
        .expect("the first request");
    assert_eq!(value(&kept, "client_name"), Some(&json!("Maria Silva")));
    assert_eq!(value(&kept, "customer"), None);

    // --- Disabling hides everything; enabling brings it back ---------------
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspend");
    assert!(office
        .get_record(VISIT, &anas.public_id, false)
        .await
        .is_err());
    assert!(office.list_reports().await.expect("reports").is_empty());
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    ana.get_record(VISIT, &anas.public_id, false)
        .await
        .expect("back");
    upgraded_automations(&office, &installer, audited).await
}

/// What an upgrade does with the starting automations its version adds to
/// an object the workspace has: only one whose every field is new on that
/// object comes, under a free name when its own is taken, and not past the
/// object's limit. Each it could not add as declared is named and audited.
async fn upgraded_automations(
    office: &ObjectService,
    installer: &ObjectService,
    mut report: Report,
) -> Report {
    let mut manifest = field_service();
    // A copy of the visit's Started at, as a new field of `object`.
    let new_field = |manifest: &mut Manifest, object: &str, name: &str| {
        let mut added = manifest
            .objects
            .iter()
            .find(|object| object.name == "visit")
            .and_then(|visit| visit.fields.iter().find(|field| field.name == "started_at"))
            .expect("started at")
            .clone();
        added.name = name.to_owned();
        manifest
            .objects
            .iter_mut()
            .find(|decl| decl.name == object)
            .expect("the object")
            .fields
            .push(added);
    };
    let noting = |manifest: &mut Manifest, name: &str, fields: &[&str]| {
        let decl = serde_json::from_value(json!({
            "name": name,
            "trigger": "update",
            "condition": "ISPICKVAL(platform.fieldservice:status, 'cancelled')",
            "set": fields
                .iter()
                .map(|field| json!({"field": field, "formula": "NOW()"}))
                .collect::<Vec<_>>(),
        }))
        .expect("an automation");
        manifest
            .objects
            .iter_mut()
            .find(|object| object.name == "visit")
            .expect("visit")
            .automations
            .push(decl);
    };
    let names = || async {
        let mut names: Vec<String> = office
            .automations(VISIT)
            .await
            .expect("automations")
            .into_iter()
            .map(|automation| automation.name)
            .collect();
        names.sort();
        names
    };
    let before = names().await;

    // One new field is not enough, nor is a field that is new on another
    // object of the plugin.
    new_field(&mut manifest, "visit", "first_at");
    new_field(&mut manifest, "job", "started_at");
    noting(&mut manifest, "old_and_new", &["finished_at", "first_at"]);
    noting(&mut manifest, "only_old", &["finished_at"]);
    noting(&mut manifest, "new_on_job", &["started_at"]);
    noting(&mut manifest, "only_new", &["first_at"]);
    let installed = installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("upgraded");
    assert!(installed
        .created_fields
        .contains(&format!("{JOB}/{}", field("started_at"))));
    assert!(installed.skipped.is_empty(), "{:?}", installed.skipped);
    let mut expected = before.clone();
    expected.push("only_new".to_owned());
    expected.sort();
    assert_eq!(names().await, expected);

    // The workspace has one of the name: it stays as it is, and the
    // plugin's comes beside it under a free name.
    let theirs: CreateAutomation = serde_json::from_value(json!({
        "name": "second",
        "trigger": "update",
        "timing": "before_save",
        "active": false,
        "actions": [{"type": "update_record", "values": [
            {"field": field("completion_notes"), "formula": "'Ours'"}]}],
    }))
    .expect("input");
    let theirs = office
        .create_automation(VISIT, theirs, context())
        .await
        .expect("the workspace's own");
    new_field(&mut manifest, "visit", "second_at");
    noting(&mut manifest, "second", &["second_at"]);
    let installed = installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("upgraded");
    assert_eq!(installed.renamed, ["visit/automations/second"]);
    report.renamed_automations += 1;
    let listed = office.automations(VISIT).await.expect("automations");
    let kept = listed
        .iter()
        .find(|automation| automation.name == "second")
        .expect("the workspace's");
    assert_eq!(
        (kept.id, kept.version, kept.active, &kept.actions),
        (theirs.id, theirs.version, false, &theirs.actions)
    );
    let added = listed
        .iter()
        .find(|automation| automation.name == "second_2")
        .expect("the plugin's");
    assert!(added.active);
    assert!(serde_json::to_string(&added.actions)
        .expect("json")
        .contains("second_at"));

    // As many as an object may have: the next is left out, and said so.
    let present = names().await.len();
    for index in present..automation::AUTOMATIONS_PER_OBJECT_MAX {
        let mut filler = serde_json::to_value(json!({
            "trigger": "update",
            "timing": "before_save",
            "active": false,
            "actions": [{"type": "update_record", "values": [
                {"field": field("completion_notes"), "formula": "'Ours'"}]}],
        }))
        .expect("json");
        filler["name"] = json!(format!("filler_{index}"));
        office
            .create_automation(
                VISIT,
                serde_json::from_value(filler).expect("input"),
                context(),
            )
            .await
            .expect("a filler");
    }
    new_field(&mut manifest, "visit", "third_at");
    noting(&mut manifest, "third", &["third_at"]);
    let installed = installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("upgraded, without it");
    assert_eq!(installed.skipped, ["visit/automations/third"]);
    report.skipped_automations += 1;
    let full = names().await;
    assert_eq!(full.len(), automation::AUTOMATIONS_PER_OBJECT_MAX);
    assert!(!full.contains(&"third".to_owned()));
    report
}

/// What On my way writes to the client, in both languages, whoever and
/// whatever is known: the client's name, the member's and the workspace's
/// may each be missing, and no text then says something untrue, such as
/// that the client works at the workspace. A workspace on the plugin's
/// earlier starting text gets this one with the upgrade; one with a text
/// of its own keeps it. Needs a `tenant` of its own.
pub async fn on_my_way_reads_well(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    const EARLIER_EN: &str = "Hi[[ {{record.job.client_name|first_word}}]][[, this is {{member.first_name}}]][[ from {{workspace.name}}]]. I am on my way.";
    const EARLIER_PT: &str = "Olá[[ {{record.job.client_name|first_word}}]][[, daqui fala {{member.first_name}}]][[, da {{workspace.name}}]]. Estou a caminho.";
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );
    let mut earlier = field_service();
    for object in &mut earlier.objects {
        for action in &mut object.quick_actions {
            if let Some(message) = &mut action.message {
                message.template = [("en", EARLIER_EN), ("pt-PT", EARLIER_PT)]
                    .map(|(language, text)| (language.to_owned(), text.to_owned()))
                    .into();
            }
        }
    }
    installer
        .install_plugin_objects(&earlier, context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let mut visits = Vec::new();
    for client in [Some("João Pereira"), None] {
        let mut job = json!({"name": "Boiler", field("client_phone"): "+351 912 345 678"});
        if let Some(client) = client {
            job[field("client_name")] = json!(client);
        }
        let job = office
            .create_record(JOB, &body(job), context())
            .await
            .expect("a job");
        let visit = office
            .create_record(
                VISIT,
                &body(json!({
                    "name": "First visit",
                    field("job"): job.public_id,
                    field("scheduled_start"): "2026-07-01T09:00:00Z",
                    field("scheduled_end"): "2026-07-01T10:00:00Z",
                })),
                context(),
            )
            .await
            .expect("a visit");
        visits.push(visit.public_id);
    }
    let written =
        |visit: String, language: &'static str, member: Option<&str>, name: Option<&str>| {
            let sender = MessageSender {
                member_name: member.map(str::to_owned),
                workspace_name: name.map(str::to_owned),
            };
            let office = office.clone();
            async move {
                match office
                    .prepare_action_message(VISIT, &visit, "on_my_way", Some(language), &sender)
                    .await
                    .expect("prepared")
                {
                    PreparedMessage::Ready { body, .. } => body,
                    other => panic!("no message: {other:?}"),
                }
            }
        };
    let (nick, company) = (Some("Nick Costa"), Some("Silva Lda"));
    assert_eq!(
        written(visits[0].clone(), "pt-PT", None, company).await,
        "Olá João Pereira, da Silva Lda. Estou a caminho.",
        "what the earlier text wrote"
    );

    // --- The upgrade replaces the plugin's own starting text ----------------
    installer
        .install_plugin_objects(&field_service(), context())
        .await
        .expect("upgrade");
    for (with_client, member, name, english, portuguese) in [
        (
            true,
            nick,
            company,
            "Hi João Pereira, this is Nick from Silva Lda. I am on my way.",
            "Olá João Pereira, daqui fala Nick, da Silva Lda. Estou a caminho.",
        ),
        (
            true,
            None,
            company,
            "Hi João Pereira. I am on my way.",
            "Olá João Pereira. Estou a caminho.",
        ),
        // Every workspace has a name; without one the text still reads well.
        (
            true,
            nick,
            None,
            "Hi João Pereira. I am on my way.",
            "Olá João Pereira. Estou a caminho.",
        ),
        (
            true,
            None,
            None,
            "Hi João Pereira. I am on my way.",
            "Olá João Pereira. Estou a caminho.",
        ),
        (
            false,
            nick,
            company,
            "Hi, this is Nick from Silva Lda. I am on my way.",
            "Olá, daqui fala Nick, da Silva Lda. Estou a caminho.",
        ),
        (
            false,
            None,
            company,
            "Hi. I am on my way.",
            "Olá. Estou a caminho.",
        ),
        (
            false,
            nick,
            None,
            "Hi. I am on my way.",
            "Olá. Estou a caminho.",
        ),
        (
            false,
            None,
            None,
            "Hi. I am on my way.",
            "Olá. Estou a caminho.",
        ),
    ] {
        let visit = &visits[usize::from(!with_client)];
        for (language, expected) in [("en", english), ("pt-PT", portuguese), ("pt", portuguese)] {
            assert_eq!(
                written(visit.clone(), language, member, name).await,
                expected,
                "{language}"
            );
        }
    }

    // --- A text the workspace saved is its own, even the earlier one -------
    installer
        .install_plugin_objects(&earlier, context())
        .await
        .expect("back to the earlier text");
    for own in ["Já vou, {{member.first_name}}", EARLIER_PT] {
        let version = office
            .action_message_template(VISIT, "on_my_way")
            .await
            .expect("the template")
            .action
            .version;
        office
            .update_action_message(
                VISIT,
                "on_my_way",
                UpdateActionMessage {
                    expected_version: version,
                    body: Some(own.to_owned()),
                },
                context(),
            )
            .await
            .expect("the workspace's text");
        installer
            .install_plugin_objects(&field_service(), context())
            .await
            .expect("upgrade");
        let kept = office
            .action_message_template(VISIT, "on_my_way")
            .await
            .expect("the template")
            .action
            .message
            .expect("a message");
        assert_eq!(kept.body.as_deref(), Some(own));
        assert_ne!(kept.defaults["pt-PT"], EARLIER_PT);
    }
}

/// A device takes Visit's actions whole from the server: Done's second
/// press, On my way's message with no fields, and the plugin that declared
/// each, so its card offers the same actions the same way. Replicas are on
/// SQLite only, so only that store runs it, after [`run`] in `tenant`.
pub async fn replica_keeps_visit_actions(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(&store, caller(tenant, office_id, &ADMIN_PERMISSIONS, &[]));
    let device = service(
        &store,
        caller(Uuid::now_v7(), office_id, &[], &[Uuid::now_v7()]),
    )
    .with_replica()
    .with_client_ids();
    let mut described = Vec::new();
    for (listed, _) in office.list_objects().await.expect("objects") {
        let (object, _) = office.describe(&listed.api_name).await.expect("describe");
        let actions = office
            .quick_actions(&object.api_name)
            .await
            .expect("quick actions");
        let full = AccessFlags {
            read: true,
            create: true,
            edit: true,
            delete: true,
            ..AccessFlags::default()
        };
        described.push(
            RemoteObject::from_definition(&object, full, Some(&[])).with_quick_actions(&actions),
        );
    }
    let applied = device
        .apply_remote_definitions(&described)
        .await
        .expect("the device takes the definitions");
    assert!(
        applied.deferred_quick_actions.is_empty(),
        "{:?}",
        applied.deferred_quick_actions
    );
    let on_device: Vec<_> = device
        .quick_actions(VISIT)
        .await
        .expect("the device's actions")
        .into_iter()
        .map(|action| {
            (
                action.name,
                action.fields.is_empty(),
                action.confirm,
                action.message.is_some(),
                action.owner_plugin,
            )
        })
        .collect();
    assert_eq!(
        on_device,
        [
            (
                "on_my_way".to_owned(),
                true,
                false,
                true,
                Some(PLUGIN.to_owned())
            ),
            (
                "start".to_owned(),
                true,
                false,
                false,
                Some(PLUGIN.to_owned())
            ),
            (
                "done".to_owned(),
                false,
                true,
                false,
                Some(PLUGIN.to_owned())
            ),
            (
                "not_going".to_owned(),
                true,
                true,
                false,
                Some(PLUGIN.to_owned())
            ),
        ]
    );
}
