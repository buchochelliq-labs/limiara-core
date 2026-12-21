//! Guided creates on every backend (ADR 0046 §6 and §8): each member is
//! served only what they may do. A member who may not create the main
//! object gets no guided create; steps, create options, relationships,
//! fields and `sets` the member cannot use are left out; a step whose
//! objects are not in service asks its fallback fields; a disabled plugin
//! offers none; and a dependency's objects the workspace lacks are reported
//! when the plugin is enabled.

use super::{caller, context, service, ADMIN_PERMISSIONS};
use platform_objects::*;
use plugin_contract::Manifest;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "example.guided";
const REQUEST: &str = "example.guided:request";
const CUSTOMER: &str = "example.guided:customer";
const PERSON: &str = "example.guided:person";
const SITE: &str = "example.guided:site";
const SITE_CONTACT: &str = "example.guided:site_contact";
const VISIT: &str = "example.guided:visit";
const NOTES: &str = "example.notes";
const NOTE: &str = "example.notes:note";
const PRIORITY_WRITE: &str = "guided.priority.write";

fn f(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

pub fn manifest() -> Manifest {
    Manifest::parse_toml(
        r#"
manifest_version = 1
id = "example.guided"
name = "Guided"
version = "0.1.0"
description = "A guided create over the platform's step kinds"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[dependencies."example.absent"]
version = ">=0.1.0"

[optional_dependencies."example.notes"]
version = ">=0.1.0"

[[permissions]]
id = "guided.priority.write"
description = "Set a request's priority"

[[objects]]
name = "customer"
label = "Customer"
plural_label = "Customers"
key_prefix = "gcu"

[[objects.fields]]
name = "kind"
label = "Kind"
field_type = "text"

[[objects]]
name = "person"
label = "Person"
plural_label = "People"
key_prefix = "gpe"

[[objects.fields]]
name = "customer"
label = "Customer"
field_type = "lookup"
reference_object = "example.guided:customer"

[[objects.fields]]
name = "mobile"
label = "Mobile"
field_type = "phone"

[[objects]]
name = "site"
label = "Site"
plural_label = "Sites"
key_prefix = "gsi"

[[objects.fields]]
name = "address"
label = "Address"
field_type = "address"

[[objects.fields]]
name = "primary_contact"
label = "Primary contact"
field_type = "lookup"
reference_object = "example.guided:person"

[[objects]]
name = "site_contact"
label = "Site contact"
plural_label = "Site contacts"
key_prefix = "gsc"

[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "example.guided:site"

[[objects.fields]]
name = "roles"
label = "Roles"
field_type = "text"

[[objects]]
name = "request"
label = "Request"
plural_label = "Requests"
key_prefix = "grq"

[[objects.fields]]
name = "client_name"
label = "Client name"
field_type = "text"

[[objects.fields]]
name = "address"
label = "Address"
field_type = "address"

[[objects.fields]]
name = "description"
label = "Description"
field_type = "long_text"

[[objects.fields]]
name = "priority"
label = "Priority"
field_type = "text"
write_permission = "guided.priority.write"

[[objects.fields]]
name = "customer"
label = "Customer"
field_type = "lookup"
reference_object = "example.guided:customer"

[[objects.fields]]
name = "reported_by"
label = "Reported by"
field_type = "lookup"
reference_object = "example.guided:person"

[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "example.guided:site"

[[objects]]
name = "visit"
label = "Visit"
plural_label = "Visits"
key_prefix = "gvi"

[[objects.fields]]
name = "request"
label = "Request"
field_type = "lookup"
reference_object = "example.guided:request"
write_permission = "guided.priority.write"

[[objects.fields]]
name = "starts"
label = "Starts"
field_type = "date_time"

[[guided_creates]]
name = "new_request"
label = "New request"
object = "request"

[[guided_creates.steps]]
name = "who"
kind = "pick_or_create"
title = "Who is the customer?"
objects = ["customer", "person"]
create_options = ["new_individual"]
sets = { customer = "@{who.customer}", reported_by = "@{who.id}" }

[[guided_creates.steps]]
name = "legacy"
kind = "pick_or_create"
title = "Anything else?"
objects = ["example.absent:thing"]
fallback_fields = ["client_name"]

[[guided_creates.steps]]
name = "where"
kind = "place"
title = "Where is the work?"
object = "site"
address_field = "address"
relationship = { object = "site_contact", role_field = "roles", primary_field = "primary_contact" }
sets = { site = "@{where.id}" }
fallback_fields = ["address"]

[[guided_creates.steps]]
name = "work"
kind = "fields"
title = "What's needed?"
fields = ["name", "description", "priority"]

[[guided_creates.steps]]
name = "follow_up"
kind = "optional_record"
title = "Add a note?"
object = "example.notes:note"
fields = ["body"]

[[guided_creates.steps]]
name = "check"
kind = "review"
title = "Check and create"

[[guided_creates.create_options]]
name = "new_individual"
label = "New individual"

[[guided_creates.create_options.records]]
name = "household"
object = "customer"
values = { kind = "consumer" }

[[guided_creates.create_options.records]]
name = "someone"
object = "person"
fields = ["name", "mobile"]
values = { customer = "@{household.id}" }
"#,
    )
    .expect("the guided manifest parses")
}

/// The optional dependency whose note the guided create may make.
pub fn notes() -> Manifest {
    Manifest::parse_toml(
        r#"
manifest_version = 1
id = "example.notes"
name = "Notes"
version = "0.1.0"
description = "Notes a guided create may add"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[[objects]]
name = "note"
label = "Note"
plural_label = "Notes"
key_prefix = "gno"

[[objects.fields]]
name = "body"
label = "Body"
field_type = "long_text"

[[objects.fields]]
name = "customer"
label = "Customer"
field_type = "text"
"#,
    )
    .expect("the notes manifest parses")
}

fn flags(read: bool, create: bool) -> AccessFlags {
    AccessFlags {
        read,
        create,
        edit: create,
        ..AccessFlags::default()
    }
}

fn step<'a>(guided: &'a ResolvedGuidedCreate, name: &str) -> Option<&'a ResolvedGuidedStep> {
    guided.steps.iter().find(|step| step.name == name)
}

fn names(guided: &ResolvedGuidedCreate) -> Vec<&str> {
    guided.steps.iter().map(|step| step.name.as_str()).collect()
}

/// A set from `step`'s `part`, reading `from_fields` (object, field) of
/// what it picked; none for the picked record's own id.
fn set(field: &str, step: &str, part: &str, from_fields: &[(&str, &str)]) -> ResolvedSet {
    ResolvedSet {
        field: field.to_owned(),
        step: step.to_owned(),
        part: part.to_owned(),
        from_fields: from_fields
            .iter()
            .map(|(object, field)| ((*object).to_owned(), (*field).to_owned()))
            .collect(),
    }
}

async fn one(engine: &ObjectService, plugins: &[&Manifest]) -> ResolvedGuidedCreate {
    let mut resolved = engine
        .resolve_guided_creates(plugins)
        .await
        .expect("guided creates");
    assert_eq!(resolved.len(), 1, "{resolved:?}");
    resolved.remove(0)
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin_id = Uuid::now_v7();
    let mut permissions = ADMIN_PERMISSIONS.to_vec();
    permissions.push(PRIORITY_WRITE);
    let admin = service(&store, caller(tenant, admin_id, &permissions, &[]));
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, admin_id, PLUGIN),
    );
    let manifest = manifest();
    let plugins: [&Manifest; 1] = [&manifest];

    // --- Installed but not in service: nothing, even for an administrator --
    installer
        .install_plugin_objects(&manifest, context())
        .await
        .expect("install");
    assert!(admin
        .resolve_guided_creates(&plugins)
        .await
        .expect("guided")
        .is_empty());
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");
    let notes_installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, admin_id, NOTES),
    );
    notes_installer
        .install_plugin_objects(&notes(), context())
        .await
        .expect("install notes");
    notes_installer
        .resume_plugin_objects(NOTES, context())
        .await
        .expect("resume notes");

    // --- Enabling reports the dependency's object the workspace lacks -------
    let issues = installer
        .check_plugin_guided_creates(&manifest)
        .await
        .expect("check");
    assert_eq!(
        issues,
        [PluginGuidedCreateIssue {
            guided_create: "new_request".into(),
            item: "example.absent:thing".into(),
            code: guided_creates::PLUGIN_GUIDED_CREATE_UNRESOLVED,
        }]
    );
    assert!(matches!(
        admin.check_plugin_guided_creates(&manifest).await,
        Err(ObjectError::PermissionDenied)
    ));
    // A field of what a dependency's step makes, used in `sets`, is checked
    // too: one the object declares is fine, one it lacks is reported.
    for (part, reported) in [("body", false), ("missing", true)] {
        let mut changed = manifest.clone();
        changed.guided_creates[0].steps[4]
            .sets
            .insert("customer".into(), format!("@{{follow_up.{part}}}"));
        let found = installer
            .check_plugin_guided_creates(&changed)
            .await
            .expect("check");
        let items: Vec<&str> = found.iter().map(|issue| issue.item.as_str()).collect();
        if reported {
            assert_eq!(
                items,
                [
                    "example.absent:thing",
                    "example.notes:note.example.notes:missing"
                ]
            );
        } else {
            assert_eq!(items, ["example.absent:thing"]);
        }
    }

    // --- Everything, for a member who may do everything ----------------------
    let full = one(&admin, &plugins).await;
    assert_eq!(full.id, "example.guided:new_request");
    assert_eq!(full.object, REQUEST);
    assert_eq!(
        names(&full),
        ["who", "legacy", "where", "work", "follow_up", "check"]
    );
    let who = step(&full, "who").expect("who");
    assert_eq!(who.kind, "pick_or_create");
    assert_eq!(who.objects, [CUSTOMER, PERSON]);
    assert_eq!(who.create_options.len(), 1);
    let option = &who.create_options[0];
    assert_eq!(option.records[0].object, CUSTOMER);
    assert_eq!(
        option.records[0].values.get(&f("kind")).map(String::as_str),
        Some("consumer")
    );
    assert_eq!(option.records[1].fields, ["name".to_owned(), f("mobile")]);
    assert_eq!(
        option.records[1]
            .values
            .get(&f("customer"))
            .map(String::as_str),
        Some("@{household.id}")
    );
    assert_eq!(
        who.sets,
        [
            set(
                &f("customer"),
                "who",
                "customer",
                &[(PERSON, &f("customer"))]
            ),
            set(&f("reported_by"), "who", "id", &[]),
        ]
    );
    // Not in service: its fallback fields, asked as a fields step.
    let legacy = step(&full, "legacy").expect("legacy");
    assert_eq!(legacy.kind, "fields");
    assert!(legacy.fallback);
    assert_eq!(legacy.fields, [f("client_name")]);
    assert!(legacy.objects.is_empty());
    let place = step(&full, "where").expect("where");
    assert_eq!(place.kind, "place");
    assert_eq!(place.object.as_deref(), Some(SITE));
    assert_eq!(place.address_field.as_deref(), Some(f("address").as_str()));
    assert!(place.can_create);
    let relationship = place.relationship.as_ref().expect("relationship");
    assert_eq!(relationship.object, SITE_CONTACT);
    assert_eq!(
        relationship.role_field.as_deref(),
        Some(f("roles").as_str())
    );
    assert_eq!(
        relationship.primary_field.as_deref(),
        Some(f("primary_contact").as_str())
    );
    assert_eq!(place.sets, [set(&f("site"), "where", "id", &[])]);
    assert_eq!(
        step(&full, "work").expect("work").fields,
        ["name".to_owned(), f("description"), f("priority")]
    );
    let follow_up = step(&full, "follow_up").expect("follow up");
    assert_eq!(follow_up.object.as_deref(), Some(NOTE));
    assert_eq!(follow_up.fields, ["example.notes:body"]);
    // A step searching two plugins' objects reads each one's own field.
    let mut mixed = manifest.clone();
    mixed.guided_creates[0].steps[0]
        .objects
        .push(NOTE.to_owned());
    let mixed_plugins: [&Manifest; 1] = [&mixed];
    let resolved = one(&admin, &mixed_plugins).await;
    assert_eq!(
        step(&resolved, "who").expect("who").sets[0],
        set(
            &f("customer"),
            "who",
            "customer",
            &[(NOTE, "example.notes:customer"), (PERSON, &f("customer"))]
        )
    );
    // A part that names one of the step's objects is that record's id
    // when the member picks one: picking a customer sets the customer.
    let mut customers_only = manifest.clone();
    customers_only.guided_creates[0].steps[0].objects = vec!["customer".to_owned()];
    let customers_plugins: [&Manifest; 1] = [&customers_only];
    let resolved = one(&admin, &customers_plugins).await;
    assert_eq!(
        step(&resolved, "who").expect("who").sets[0],
        set(&f("customer"), "who", "customer", &[])
    );
    let serialised = serde_json::to_value(&full).expect("json");
    assert_eq!(
        serialised["steps"][0]["sets"][0]["from_fields"][PERSON],
        f("customer")
    );
    assert!(serialised["steps"][0]["sets"][1]
        .get("from_fields")
        .is_none());
    assert_eq!(serialised["steps"][0]["sets"][0]["part"], "customer");
    assert_eq!(serialised["steps"][0]["sets"][1]["part"], "id");
    assert_eq!(serialised["steps"][1]["fallback"], true);
    assert!(serialised["steps"][0].get("fallback").is_none());

    // --- A record made after the request, pointing at it ---------------------
    let mut linked = manifest.clone();
    let mut first_visit = linked.guided_creates[0].steps[4].clone();
    first_visit.name = "first_visit".into();
    first_visit.object = Some("visit".into());
    first_visit.fields = vec!["starts".into()];
    first_visit.main_field = Some("request".into());
    linked.guided_creates[0].steps.insert(5, first_visit);
    // A later step naming it in `sets` gets nothing from it: it does not
    // exist when the request is made. (The contract refuses this too.)
    linked.guided_creates[0].steps[6]
        .sets
        .insert("description".into(), "@{first_visit.id}".into());
    let linked_plugins: [&Manifest; 1] = [&linked];
    let resolved = one(&admin, &linked_plugins).await;
    let visit = step(&resolved, "first_visit").expect("first visit");
    assert_eq!(visit.kind, "optional_record");
    assert_eq!(visit.object.as_deref(), Some(VISIT));
    assert_eq!(visit.main_field.as_deref(), Some(f("request").as_str()));
    assert_eq!(visit.fields, [f("starts")]);
    assert!(step(&resolved, "check").expect("check").sets.is_empty());
    let serialised = serde_json::to_value(&resolved).expect("json");
    assert_eq!(serialised["steps"][5]["main_field"], f("request"));
    assert!(serialised["steps"][4].get("main_field").is_none());

    // --- A member who may only read requests gets none -----------------------
    let reader_role = Uuid::now_v7();
    admin
        .set_object_permission(REQUEST, reader_role, flags(true, false), context())
        .await
        .expect("reader");
    let reader = service(&store, caller(tenant, Uuid::now_v7(), &[], &[reader_role]));
    assert!(reader
        .resolve_guided_creates(&plugins)
        .await
        .expect("guided")
        .is_empty());

    // --- A member who may create requests but little else --------------------
    let desk_role = Uuid::now_v7();
    for (object, access) in [
        (REQUEST, flags(true, true)),
        (CUSTOMER, flags(true, false)),
        (PERSON, flags(true, false)),
        (SITE, flags(true, true)),
        (VISIT, flags(true, true)),
    ] {
        admin
            .set_object_permission(object, desk_role, access, context())
            .await
            .expect("desk");
    }
    let desk = service(&store, caller(tenant, Uuid::now_v7(), &[], &[desk_role]));
    let limited = one(&desk, &plugins).await;
    // No note: the optional record is left out.
    assert_eq!(names(&limited), ["who", "legacy", "where", "work", "check"]);
    let who = step(&limited, "who").expect("who");
    assert_eq!(who.objects, [CUSTOMER, PERSON]);
    // They may not create customers, so the option that makes one is gone.
    assert!(who.create_options.is_empty());
    let place = step(&limited, "where").expect("where");
    assert!(place.can_create);
    // They may not create site contacts: no relationship.
    assert!(place.relationship.is_none());
    // They may make visits but not set a visit's request (it needs a write
    // permission they do not hold), so the linked visit is left out.
    assert!(step(&one(&desk, &linked_plugins).await, "first_visit").is_none());
    // Priority needs a write permission they do not hold.
    assert_eq!(
        step(&limited, "work").expect("work").fields,
        ["name".to_owned(), f("description")]
    );

    // --- One who may create requests and nothing around them -----------------
    let alone_role = Uuid::now_v7();
    admin
        .set_object_permission(REQUEST, alone_role, flags(true, true), context())
        .await
        .expect("alone");
    let alone = service(&store, caller(tenant, Uuid::now_v7(), &[], &[alone_role]));
    let bare = one(&alone, &plugins).await;
    // Their objects are in service, so no fallback: the steps are left out,
    // with their sets.
    assert_eq!(names(&bare), ["legacy", "work", "check"]);
    assert!(bare.steps.iter().all(|step| step.sets.is_empty()));

    // --- An optional record whose plugin is disabled asks its fallback -------
    notes_installer
        .suspend_plugin_objects(NOTES, context())
        .await
        .expect("suspend notes");
    let mut falling = manifest.clone();
    falling.guided_creates[0].steps[4].fallback_fields = vec!["description".into()];
    let falling_plugins: [&Manifest; 1] = [&falling];
    let resolved = one(&admin, &falling_plugins).await;
    let follow_up = step(&resolved, "follow_up").expect("its fallback");
    assert_eq!(follow_up.kind, "fields");
    assert!(follow_up.fallback);
    assert_eq!(follow_up.fields, [f("description")]);
    assert!(follow_up.object.is_none());
    // Without fallback fields, the step is left out.
    assert!(step(&one(&admin, &plugins).await, "follow_up").is_none());

    // --- A disabled plugin offers none ----------------------------------------
    installer
        .suspend_plugin_objects(PLUGIN, context())
        .await
        .expect("suspend");
    assert!(admin
        .resolve_guided_creates(&plugins)
        .await
        .expect("guided")
        .is_empty());
}
