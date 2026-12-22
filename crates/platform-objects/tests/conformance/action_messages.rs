//! Messages a quick action prepares (ADR 0041 §9) on every backend: a
//! plugin declares the message on its action; the engine writes it for one
//! record as the member, so a field or record they cannot read never shows
//! and the number is only a phone field they can read; the text is plain
//! and at most 300 characters; the workspace's own template is checked
//! when saved, changed only by who may customise the object, and audited
//! without its text.

use super::{body, caller, codes, context, service, ADMIN_PERMISSIONS};
use platform_objects::action_messages::{MESSAGE_FIELD_UNKNOWN, MESSAGE_TEMPLATE_INVALID};
use platform_objects::*;
use plugin_contract::Manifest;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const PLUGIN: &str = "example.calls";
const CLIENT: &str = "example.calls:client";
const CALL: &str = "example.calls:call";
const NUMBERS: &str = "calls.numbers.read";
const CODES: &str = "calls.codes.read";
/// Text the workspace's template holds, which no audit entry or event may.
pub const TEMPLATE_MARK: &str = "Zebra crossing";
/// The workspace's text an upgrade drops; its digest is in the audit.
pub const UPGRADE_MARK: &str = "Quokka";

fn field(name: &str) -> String {
    format!("{PLUGIN}:{name}")
}

fn manifest_text() -> String {
    r#"
manifest_version = 1
id = "example.calls"
name = "Calls"
version = "0.1.0"
description = "House calls"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[[permissions]]
id = "calls.numbers.read"
description = "Read clients' mobile numbers"
[[permissions]]
id = "calls.codes.read"
description = "Read clients' door codes"

[storage]
backends = ["postgres", "sqlite"]

[capabilities]
database = false
audit = false
event_publish = []
event_consume = []
outbound_http = []
secrets = []
object_storage = false

[[objects]]
name = "client"
label = "Client"
plural_label = "Clients"
key_prefix = "cli"
sharing_model = "read"

[[objects.fields]]
name = "mobile"
label = "Mobile"
field_type = "phone"
read_permission = "calls.numbers.read"

[[objects.fields]]
name = "landline"
label = "Landline"
field_type = "phone"

[[objects.fields]]
name = "door_code"
label = "Door code"
field_type = "text"
max_length = 255
read_permission = "calls.codes.read"

[[objects.fields]]
name = "town"
label = "Town"
field_type = "text"
max_length = 255

[[objects]]
name = "call"
label = "Call"
plural_label = "Calls"
key_prefix = "cal"
sharing_model = "read"

[[objects.fields]]
name = "client"
label = "Client"
field_type = "lookup"
reference_object = "example.calls:client"

[[objects.fields]]
name = "agent"
label = "Agent"
field_type = "lookup"
reference_object = "example.calls:client"
read_permission = "calls.codes.read"

[[objects.fields]]
name = "site_phone"
label = "Site phone"
field_type = "phone"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
required = true
options = [
  { value = "planned", label = "Planned", default = true },
  { value = "leaving", label = "Leaving" },
]

[[objects.quick_actions]]
name = "leave"
label = "Leave"
presets = { status = "leaving" }
offered_when = { field = "status", values = ["planned"] }

[objects.quick_actions.message]
to = ["client.mobile", "client.landline", "site_phone"]

[objects.quick_actions.message.template]
en = "Hi[[ {{record.client.name|first_word}}]][[ of {{record.client.town}}]]. Coming for {{record.name}}[[, {{member.first_name}}]][[ from {{workspace.name}}]].[[ Code {{record.client.door_code}}.]]"
pt-PT = "Olá[[ {{record.client.name|first_word}}]][[, daqui fala {{member.first_name}}]][[, da {{workspace.name}}]]. Estou a caminho."
"#
    .to_owned()
}

fn manifest() -> Manifest {
    let mut manifest = Manifest::parse_toml(&manifest_text()).expect("the manifest parses");
    // Clients are a resource other plugins may add fields to.
    for object in &mut manifest.objects {
        if object.name == "client" {
            object.resource = Some("example.calls.client".into());
        }
    }
    manifest
}

/// Another plugin's field on clients: `example.loyalty:nickname`.
fn extender() -> Manifest {
    Manifest::parse_toml(
        r#"
manifest_version = 1
id = "example.loyalty"
name = "Loyalty"
version = "0.1.0"
description = "Loyalty"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[dependencies."example.calls"]
version = ">=0.1.0"
reasons = ["extension"]

[[permissions]]
id = "loyalty.read"
description = "Read loyalty details"
[[permissions]]
id = "loyalty.write"
description = "Change loyalty details"

[[extensions.fields]]
host = "example.calls"
target = "example.calls.client"
key = "nickname"
label = "Nickname"
field_type = "text"
max_length = 100
read_permission = "loyalty.read"
write_permission = "loyalty.write"

[storage]
backends = ["postgres", "sqlite"]

[capabilities]
database = false
audit = false
event_publish = []
event_consume = []
outbound_http = []
secrets = []
object_storage = false
"#,
    )
    .expect("the extender parses")
}

fn sender() -> MessageSender {
    MessageSender {
        member_name: Some("Ana Maria Costa".into()),
        workspace_name: Some("Lume & Filhos".into()),
    }
}

async fn prepare(member: &ObjectService, call: &Record, locale: Option<&str>) -> PreparedMessage {
    member
        .prepare_action_message(CALL, &call.public_id, "leave", locale, &sender())
        .await
        .expect("a prepared message")
}

fn ready(message: PreparedMessage) -> (String, String) {
    match message {
        PreparedMessage::Ready { to, body } => (to, body),
        other => panic!("no message: {other:?}"),
    }
}

async fn set_template(who: &ObjectService, text: Option<&str>) -> Result<QuickAction, ObjectError> {
    let version = who
        .action_message_template(CALL, "leave")
        .await
        .expect("the template")
        .action
        .version;
    who.update_action_message(
        CALL,
        "leave",
        UpdateActionMessage {
            expected_version: version,
            body: text.map(str::to_owned),
        },
        context(),
    )
    .await
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let office_id = Uuid::now_v7();
    let office = service(
        &store,
        caller(
            tenant,
            office_id,
            &[ADMIN_PERMISSIONS[0], ADMIN_PERMISSIONS[1], NUMBERS, CODES],
            &[],
        ),
    );
    let installer = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, PLUGIN),
    );

    // --- A manifest whose message names what a message may not --------------
    for (broken, with) in [
        // Not a phone field.
        (
            "to = [\"client.mobile\", \"client.landline\", \"site_phone\"]",
            "to = [\"client.town\"]",
        ),
        // A field the client does not have.
        ("{{record.client.town}}", "{{record.client.salary}}"),
        // Not something a message may show.
        ("[[, {{member.first_name}}]]", "[[, {{member.email}}]]"),
        // A picklist is not short plain text.
        ("for {{record.name}}", "for {{record.status}}"),
        // An optional part with nothing optional in it.
        ("[[ from {{workspace.name}}]]", "[[ from us]]"),
    ] {
        let text = manifest_text().replace(broken, with);
        assert_ne!(text, manifest_text(), "{broken}");
        // What the manifest's own reading does not refuse, the install does.
        let Ok(parsed) = Manifest::parse_toml(&text) else {
            continue;
        };
        let refused = installer
            .install_plugin_objects(&parsed, context())
            .await
            .expect_err("refused");
        assert!(
            codes(&refused)
                .iter()
                .any(|code| code.starts_with("quick_actions.message_")),
            "{with}: {refused:?}"
        );
    }

    installer
        .install_plugin_objects(&manifest(), context())
        .await
        .expect("install");
    installer
        .resume_plugin_objects(PLUGIN, context())
        .await
        .expect("resume");

    // The action carries its message by API names, with no text of the
    // workspace's own yet.
    let actions = office.quick_actions(CALL).await.expect("actions");
    let message = actions[0].message.as_ref().expect("a message");
    assert_eq!(
        message.to,
        ["client.mobile", "client.landline", "site_phone"]
    );
    assert_eq!(message.body, None);
    assert!(message.defaults["en"].contains("{{record.client.name|first_word}}"));

    // --- Members -------------------------------------------------------------
    let role = Uuid::now_v7();
    let calls_only = Uuid::now_v7();
    let access = AccessFlags {
        read: true,
        create: true,
        edit: true,
        ..AccessFlags::default()
    };
    for object in [CLIENT, CALL] {
        office
            .set_object_permission(object, role, access, context())
            .await
            .expect("access");
    }
    office
        .set_object_permission(CALL, calls_only, access, context())
        .await
        .expect("access");
    let member = |permissions: &[&str], roles: &[Uuid]| {
        service(&store, caller(tenant, Uuid::now_v7(), permissions, roles))
    };
    let trusted = member(&[NUMBERS, CODES], &[role]);
    let plain = member(&[], &[role]);
    let outsider = member(&[NUMBERS, CODES], &[calls_only]);

    let client = office
        .create_record(
            CLIENT,
            &body(json!({
                "name": "Maria Silva",
                field("mobile"): "+351 912 345 678",
                field("landline"): "+351 213 456 789",
                field("door_code"): "4711",
                field("town"): "Lisboa",
            })),
            context(),
        )
        .await
        .expect("a client");
    let call = office
        .create_record(
            CALL,
            &body(json!({"name": "Boiler service", field("client"): client.public_id})),
            context(),
        )
        .await
        .expect("a call");

    // --- Written as the member -----------------------------------------------
    // Everything readable: the mobile first, and every merge field.
    assert_eq!(
        ready(prepare(&trusted, &call, Some("en")).await),
        (
            "+351912345678".to_owned(),
            "Hi Maria of Lisboa. Coming for Boiler service, Ana from Lume & Filhos. Code 4711."
                .to_owned()
        )
    );
    // The member's language chooses among the plugin's templates.
    assert_eq!(
        ready(prepare(&trusted, &call, Some("pt-PT")).await).1,
        "Olá Maria, daqui fala Ana, da Lume & Filhos. Estou a caminho."
    );
    assert_eq!(
        ready(prepare(&trusted, &call, Some("pt")).await).1,
        "Olá Maria, daqui fala Ana, da Lume & Filhos. Estou a caminho."
    );
    assert!(ready(prepare(&trusted, &call, Some("fr")).await)
        .1
        .starts_with("Hi Maria"));
    // Hidden fields are absent: the mobile gives way to the landline, and
    // the door code is left empty. Nothing of either is in the answer.
    let (to, text) = ready(prepare(&plain, &call, Some("en")).await);
    assert_eq!(to, "+351213456789");
    assert_eq!(
        text,
        "Hi Maria of Lisboa. Coming for Boiler service, Ana from Lume & Filhos."
    );
    assert!(!text.contains("4711") && !to.contains("912345678"));
    // A member who cannot read clients at all gets nothing of the client:
    // no name, no town, and no number, since the call has none of its own.
    // The answer says a record they cannot read stood in the way, which
    // the call's own client field already told them.
    assert_eq!(
        prepare(&outsider, &call, Some("en")).await,
        PreparedMessage::Unread
    );
    let with_site = office
        .update_record(
            CALL,
            &call.public_id,
            call.version,
            &body(json!({field("site_phone"): "+351 (21) 000-11 22 ext. 9"})),
            context(),
        )
        .await
        .expect("a site phone");
    let (to, text) = ready(prepare(&outsider, &with_site, Some("en")).await);
    assert_eq!(to, "+351210001122", "a leading + and digits only");
    assert_eq!(
        text,
        "Hi. Coming for Boiler service, Ana from Lume & Filhos."
    );

    // --- Nothing to say about the sender: the text still reads well ---------
    for (member_name, workspace_name, english, portuguese) in [
        (
            Some("Ana Maria Costa"),
            None,
            "Hi Maria of Lisboa. Coming for Boiler service, Ana. Code 4711.",
            "Olá Maria, daqui fala Ana. Estou a caminho.",
        ),
        (
            None,
            Some("Lume & Filhos"),
            "Hi Maria of Lisboa. Coming for Boiler service from Lume & Filhos. Code 4711.",
            "Olá Maria, da Lume & Filhos. Estou a caminho.",
        ),
        (
            None,
            None,
            "Hi Maria of Lisboa. Coming for Boiler service. Code 4711.",
            "Olá Maria. Estou a caminho.",
        ),
        (
            Some("  "),
            Some(""),
            "Hi Maria of Lisboa. Coming for Boiler service. Code 4711.",
            "Olá Maria. Estou a caminho.",
        ),
    ] {
        let from = MessageSender {
            member_name: member_name.map(str::to_owned),
            workspace_name: workspace_name.map(str::to_owned),
        };
        for (locale, expected) in [("en", english), ("pt-PT", portuguese)] {
            let prepared = trusted
                .prepare_action_message(CALL, &call.public_id, "leave", Some(locale), &from)
                .await
                .expect("prepared");
            assert_eq!(
                ready(prepared).1,
                expected,
                "{member_name:?} {workspace_name:?}"
            );
        }
    }
    // Someone who cannot read the call is told nothing, not even that it
    // prepares a message.
    let stranger = member(&[NUMBERS, CODES], &[]);
    assert!(matches!(
        stranger
            .prepare_action_message(CALL, &call.public_id, "leave", None, &sender())
            .await,
        Err(ObjectError::NotFound)
    ));
    // An action that prepares none, and a record that is not there.
    assert!(matches!(
        trusted
            .prepare_action_message(CALL, &call.public_id, "arrive", None, &sender())
            .await,
        Err(ObjectError::NotFound)
    ));
    assert!(matches!(
        trusted
            .prepare_action_message(CALL, "cal0000000000000x", "leave", None, &sender())
            .await,
        Err(ObjectError::NotFound)
    ));

    // --- No readable number: the status is still set -------------------------
    let bare = office
        .create_record(CLIENT, &body(json!({"name": "No Phone"})), context())
        .await
        .expect("a client without numbers");
    let quiet = trusted
        .create_record(
            CALL,
            &body(json!({"name": "Visit", field("client"): bare.public_id})),
            context(),
        )
        .await
        .expect("a call");
    let left = trusted
        .run_quick_action(
            CALL,
            &quiet.public_id,
            "leave",
            RunQuickAction {
                expected_version: quiet.version,
                values: serde_json::Map::new(),
            },
            context(),
        )
        .await
        .expect("the action runs");
    assert_eq!(left.values.get(&field("status")), Some(&json!("leaving")));
    // The message is prepared after the action ran, when it is no longer
    // offered on the record.
    assert_eq!(
        prepare(&trusted, &left, Some("en")).await,
        PreparedMessage::NoNumber
    );
    // Preparing a message changes nothing.
    let after = trusted
        .get_record(CALL, &left.public_id, false)
        .await
        .expect("the call");
    assert_eq!(after.version, left.version);

    // --- Plain text: what a record holds is never template or markup --------
    let tricky = office
        .create_record(
            CLIENT,
            &body(json!({
                "name": "{{workspace.name}} <b>&body=x</b>",
                field("mobile"): "+351 912 000 111",
                field("town"): "Porto?body=other&to=+351999",
            })),
            context(),
        )
        .await
        .expect("a client");
    let odd = office
        .create_record(
            CALL,
            &body(json!({"name": "Odd", field("client"): tricky.public_id})),
            context(),
        )
        .await
        .expect("a call");
    let (to, text) = ready(prepare(&trusted, &odd, Some("en")).await);
    assert_eq!(to, "+351912000111");
    // The braces a record holds are text, not a second merge.
    assert!(
        text.starts_with("Hi {{workspace.name}} of Porto?body=other&to=+351999. Coming"),
        "{text}"
    );
    assert_eq!(text.matches("Lume & Filhos").count(), 1);

    // --- The workspace's own template ----------------------------------------
    // Only who may customise the object reads or changes it.
    for who in [&trusted, &plain, &stranger] {
        assert!(matches!(
            who.action_message_templates(CALL).await,
            Err(ObjectError::PermissionDenied | ObjectError::NotFound)
        ));
        let denied = who
            .update_action_message(
                CALL,
                "leave",
                UpdateActionMessage {
                    expected_version: actions[0].version,
                    body: Some("Mine".into()),
                },
                context(),
            )
            .await;
        assert!(
            matches!(
                denied,
                Err(ObjectError::PermissionDenied | ObjectError::NotFound)
            ),
            "{denied:?}"
        );
    }
    let template = office
        .action_message_template(CALL, "leave")
        .await
        .expect("the template");
    let tokens: Vec<&str> = template
        .merge_fields
        .iter()
        .map(|field| field.token.as_str())
        .collect();
    for token in [
        "{{member.first_name}}",
        "{{workspace.name}}",
        "{{record.name}}",
        "{{record.site_phone}}",
        "{{record.client.name}}",
        "{{record.client.town}}",
    ] {
        assert!(tokens.contains(&token), "{token}: {tokens:?}");
    }
    assert!(!tokens.iter().any(|token| token.contains("status")));
    // Every offered merge field is one a template may hold.
    for token in &tokens {
        set_template(&office, Some(&format!("Now {token}")))
            .await
            .unwrap_or_else(|error| panic!("{token}: {error:?}"));
    }

    // Checked when saved: its syntax, its length, its characters and the
    // merge fields it names.
    let long = "x".repeat(501);
    for (text, code) in [
        ("", MESSAGE_TEMPLATE_INVALID),
        ("Hi {{member.first_name", MESSAGE_TEMPLATE_INVALID),
        ("Hi }} there", MESSAGE_TEMPLATE_INVALID),
        ("Hi {{member.first_name|upper}}", MESSAGE_TEMPLATE_INVALID),
        ("Hi\u{202e} there", MESSAGE_TEMPLATE_INVALID),
        ("Hi\u{200b} there", MESSAGE_TEMPLATE_INVALID),
        ("Line one\nLine two", MESSAGE_TEMPLATE_INVALID),
        ("Hi [[there]]", MESSAGE_TEMPLATE_INVALID),
        ("Hi [[{{member.name}}", MESSAGE_TEMPLATE_INVALID),
        (long.as_str(), MESSAGE_TEMPLATE_INVALID),
        ("Hi {{member.email}}", MESSAGE_FIELD_UNKNOWN),
        ("Hi {{record.owner}}", MESSAGE_FIELD_UNKNOWN),
        ("Hi {{record.example.calls:status}}", MESSAGE_FIELD_UNKNOWN),
        (
            "Hi {{record.example.calls:client.example.calls:nothing}}",
            MESSAGE_FIELD_UNKNOWN,
        ),
        (
            "Hi {{record.example.calls:site_phone.name}}",
            MESSAGE_FIELD_UNKNOWN,
        ),
        ("Hi {{secrets.api_key}}", MESSAGE_FIELD_UNKNOWN),
    ] {
        let refused = set_template(&office, Some(text))
            .await
            .expect_err("refused");
        assert_eq!(codes(&refused), [code], "{text:?}");
    }
    // A version read before someone else's change is refused.
    assert!(matches!(
        office
            .update_action_message(
                CALL,
                "leave",
                UpdateActionMessage {
                    expected_version: actions[0].version,
                    body: Some("Stale".into()),
                },
                context(),
            )
            .await,
        Err(ObjectError::VersionConflict)
    ));

    let ours = format!(
        "{TEMPLATE_MARK}: {{{{record.client.name}}}}, {{{{member.name}}}} is near. Code {{{{record.example.calls:client.example.calls:door_code}}}}"
    );
    let saved = set_template(&office, Some(&ours)).await.expect("saved");
    assert_eq!(
        saved
            .message
            .as_ref()
            .and_then(|message| message.body.as_deref()),
        Some(ours.as_str())
    );
    // The workspace's text is used whatever the member's language, and
    // still written as the member.
    assert_eq!(
        ready(prepare(&trusted, &call, Some("pt-PT")).await).1,
        format!("{TEMPLATE_MARK}: Maria Silva, Ana Maria Costa is near. Code 4711")
    );
    assert_eq!(
        ready(prepare(&plain, &call, Some("pt-PT")).await).1,
        format!("{TEMPLATE_MARK}: Maria Silva, Ana Maria Costa is near. Code")
    );

    // --- At most 300 characters after merging --------------------------------
    let wordy = office
        .create_record(
            CLIENT,
            &body(json!({
                "name": "N".repeat(200),
                field("mobile"): "+351 912 000 222",
                field("town"): "T".repeat(200),
            })),
            context(),
        )
        .await
        .expect("a client");
    let lengthy = office
        .create_record(
            CALL,
            &body(json!({"name": "Long", field("client"): wordy.public_id})),
            context(),
        )
        .await
        .expect("a call");
    set_template(
        &office,
        Some("{{record.example.calls:client.name}} {{record.example.calls:client.example.calls:town}} end"),
    )
    .await
    .expect("saved");
    let (_, text) = ready(prepare(&trusted, &lengthy, None).await);
    assert_eq!(text.chars().count(), 300);
    assert!(text.starts_with(&"N".repeat(200)));

    // --- An upgrade keeps the workspace's text -------------------------------
    set_template(&office, Some(&ours)).await.expect("saved");
    installer
        .install_plugin_objects(&manifest(), context())
        .await
        .expect("upgrade");
    let kept = office.quick_actions(CALL).await.expect("actions");
    assert_eq!(
        kept[0]
            .message
            .as_ref()
            .and_then(|message| message.body.as_deref()),
        Some(ours.as_str())
    );
    // Back to the plugin's own.
    let reset = set_template(&office, None).await.expect("reset");
    assert_eq!(
        reset
            .message
            .as_ref()
            .and_then(|message| message.body.as_deref()),
        None
    );
    assert!(ready(prepare(&trusted, &call, Some("en")).await)
        .1
        .starts_with("Hi Maria of Lisboa"));

    // --- A field another plugin adds to the record a lookup points at -------
    let loyalty = service(
        &store,
        ObjectCaller::plugin_installer(tenant, office_id, "example.loyalty"),
    );
    loyalty
        .install_plugin_objects(&extender(), context())
        .await
        .expect("install the extender");
    loyalty
        .resume_plugin_objects("example.loyalty", context())
        .await
        .expect("resume the extender");
    let offered = office
        .action_message_template(CALL, "leave")
        .await
        .expect("the template");
    let nickname = "{{record.client.example.loyalty:nickname}}";
    assert!(
        offered
            .merge_fields
            .iter()
            .any(|field| field.token == nickname),
        "{:?}",
        offered.merge_fields
    );
    // Every merge field the editor offers saves, that one among them.
    for field in &offered.merge_fields {
        set_template(&office, Some(&format!("Now {}", field.token)))
            .await
            .unwrap_or_else(|error| panic!("{}: {error:?}", field.token));
    }
    set_template(&office, None).await.expect("reset");

    // --- A name that is an address or an id is no name -----------------------
    for name in [
        "ana.costa@example.com",
        "018f3a52-7c1e-7b61-9d55-2f0c8a6b1e11",
    ] {
        let addressed = MessageSender {
            member_name: Some(name.into()),
            workspace_name: Some("Lume & Filhos".into()),
        };
        let (_, text) = ready(
            trusted
                .prepare_action_message(CALL, &call.public_id, "leave", Some("en"), &addressed)
                .await
                .expect("prepared"),
        );
        assert!(!text.contains(name) && !text.contains('@'), "{text}");
    }

    // --- A hidden lookup: what it points at is not followed -----------------
    let agented = office
        .create_record(
            CALL,
            &body(json!({
                "name": "With an agent",
                field("client"): client.public_id,
                field("agent"): client.public_id,
            })),
            context(),
        )
        .await
        .expect("a call with an agent");
    set_template(
        &office,
        Some("Agent {{record.agent.name}} town {{record.agent.town}} end"),
    )
    .await
    .expect("saved");
    assert_eq!(
        ready(prepare(&trusted, &agented, None).await).1,
        "Agent Maria Silva town Lisboa end"
    );
    // The same client is readable through `client`, but `agent` is hidden.
    assert_eq!(
        ready(prepare(&plain, &agented, None).await).1,
        "Agent town end"
    );
    set_template(&office, None).await.expect("reset");

    // --- Only who manages objects changes the text sent to clients -----------
    let customiser_role = Uuid::now_v7();
    office
        .set_object_permission(
            CALL,
            customiser_role,
            AccessFlags {
                customise: true,
                ..access
            },
            context(),
        )
        .await
        .expect("customise");
    let customiser = member(&[NUMBERS, CODES], &[customiser_role]);
    // They read the templates, as they customise the object.
    let seen = customiser
        .action_message_template(CALL, "leave")
        .await
        .expect("a customiser reads the template");
    for text in [Some("Mine"), None] {
        let refused = customiser
            .update_action_message(
                CALL,
                "leave",
                UpdateActionMessage {
                    expected_version: seen.action.version,
                    body: text.map(str::to_owned),
                },
                context(),
            )
            .await;
        assert!(
            matches!(refused, Err(ObjectError::PermissionDenied)),
            "{text:?}: {refused:?}"
        );
    }
    set_template(&office, Some("Managed"))
        .await
        .expect("a manager saves");
    set_template(&office, None).await.expect("a manager resets");

    // --- Record-level sharing on the referenced record -----------------------
    // Clients become private: the member still reads the object, but not
    // this client, which the office owns.
    let (client_object, _) = office.describe(CLIENT).await.expect("clients");
    office
        .update_object(
            CLIENT,
            serde_json::from_value(json!({
                "expected_version": client_object.version,
                "sharing_model": "private",
            }))
            .expect("an update"),
            context(),
        )
        .await
        .expect("private clients");
    let (to, text) = ready(prepare(&trusted, &with_site, Some("en")).await);
    assert_eq!(to, "+351210001122", "the call's own number only");
    assert!(
        !text.contains("Maria") && !text.contains("Lisboa"),
        "{text}"
    );

    // --- The preview is the engine's own writing, with sample details ------
    let sampler = MessageSender {
        member_name: Some("Ana Maria Costa".into()),
        workspace_name: Some("Lume & Filhos".into()),
    };
    let preview = |service: &ObjectService, text: &str| {
        let (service, text, sampler) = (service.clone(), text.to_owned(), sampler.clone());
        async move {
            service
                .preview_action_message(CALL, "leave", &text, &sampler)
                .await
        }
    };
    // The member's and the workspace's own names, each record detail as
    // its label, the first word where asked, optional parts as written.
    assert_eq!(
        preview(
            &office,
            "Hi[[ {{record.client.name|first_word}}]] of {{record.client.town}}, {{member.first_name}} ({{member.name|first_word}}) from {{workspace.name}} for {{record.name}}."
        )
        .await
        .expect("a preview")
        .as_deref(),
        Some("Hi ‹Name› of ‹Town›, Ana (Ana) from Lume & Filhos for ‹Name›.")
    );
    // A sender with no name: the optional part goes, as it will.
    let nameless = MessageSender::default();
    assert_eq!(
        office
            .preview_action_message(
                CALL,
                "leave",
                "On my way[[, {{member.first_name}}]].",
                &nameless
            )
            .await
            .expect("a preview")
            .as_deref(),
        Some("On my way.")
    );
    // A text that comes out empty would prepare no message: the preview
    // says so, as preparing one does, rather than showing nothing.
    assert_eq!(
        office
            .preview_action_message(CALL, "leave", "[[, {{member.first_name}}]]", &nameless)
            .await
            .expect("a preview"),
        None
    );
    // Cut as a message is cut.
    let long = format!("{} {{{{record.name}}}}", "word ".repeat(80).trim_end());
    let cut = preview(&office, &long)
        .await
        .expect("a preview")
        .expect("a text");
    assert!(cut.chars().count() <= 300 && cut.ends_with("word"), "{cut}");
    // What a save refuses, the preview refuses the same way.
    for (text, code) in [
        ("Line one\nLine two", MESSAGE_TEMPLATE_INVALID),
        ("Hi {{member.first_name", MESSAGE_TEMPLATE_INVALID),
        ("Hi {{record.secret}}", MESSAGE_FIELD_UNKNOWN),
    ] {
        match preview(&office, text).await {
            Err(ObjectError::Validation(issues)) => assert_eq!(issues[0].code, code, "{text}"),
            other => panic!("{text}: {other:?}"),
        }
    }
    // Only who manages objects previews, as only they change the text.
    assert!(matches!(
        preview(&customiser, "Hi").await,
        Err(ObjectError::PermissionDenied)
    ));
    // Nothing was saved by any of it.
    assert_eq!(
        office.quick_actions(CALL).await.expect("actions")[0]
            .message
            .as_ref()
            .and_then(|message| message.body.clone()),
        None
    );

    // --- A stored template that is no template prepares nothing -------------
    let mut tx = store.begin(tenant).await.expect("tx");
    let call_object = tx
        .object_by_api_name(CALL)
        .await
        .expect("read")
        .expect("calls");
    let mut broken = tx
        .quick_actions(call_object.id)
        .await
        .expect("actions")
        .into_iter()
        .find(|action| action.name == "leave")
        .expect("leave");
    let version = broken.version;
    if let Some(message) = broken.message.as_mut() {
        message.body = Some("Hi {{member.first_name".into());
    }
    broken.version += 1;
    assert!(tx
        .update_quick_action(&broken, version)
        .await
        .expect("stored"));
    tx.commit().await.expect("commit");
    assert_eq!(
        prepare(&office, &with_site, Some("en")).await,
        PreparedMessage::Unprepared
    );
    set_template(&office, None).await.expect("reset");

    // --- An upgrade that makes the workspace's text unusable -----------------
    // The text names another plugin's field; that plugin goes out of
    // service, and the next upgrade puts the plugin's own text back, with
    // an audit entry that says why.
    set_template(&office, Some(&format!("{UPGRADE_MARK} {nickname}")))
        .await
        .expect("saved");
    loyalty
        .suspend_plugin_objects("example.loyalty", context())
        .await
        .expect("suspend the extender");
    // Until then the editor flags the merge field that is gone.
    let flagged = office
        .action_message_template(CALL, "leave")
        .await
        .expect("the template");
    assert_eq!(flagged.stale, [nickname]);
    assert!(flagged.can_edit);
    assert!(!seen.can_edit, "a customiser reads but does not edit");
    // It reads as empty meanwhile.
    assert_eq!(
        ready(prepare(&office, &with_site, None).await).1,
        UPGRADE_MARK
    );
    let mut upgraded = manifest();
    upgraded.version.patch += 1;
    for object in &mut upgraded.objects {
        for action in &mut object.quick_actions {
            action.label = "Leave now".into();
        }
    }
    installer
        .install_plugin_objects(&upgraded, context())
        .await
        .expect("upgrade");
    let after = office.quick_actions(CALL).await.expect("actions");
    assert_eq!(
        after[0]
            .message
            .as_ref()
            .and_then(|message| message.body.as_deref()),
        None
    );

    // The Next card says which of its actions prepare a message; the
    // card itself carries no number and no text.
    let described = serde_json::to_value(&after[0]).expect("json");
    assert_eq!(described["message"]["to"][2], "site_phone");
}
