//! Workspace settings on every backend (ADR 0045 E2): any member reads the
//! workspace's time zone, only administrators change it, and `TODAY` in
//! queries, lookup filters and formulas is today's date in that zone. A
//! workspace that chose none uses the system's.

use super::{body, caller, codes, context, field, object, service, ADMIN_PERMISSIONS};
use chrono::{Duration, Utc};
use platform_objects::*;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

/// Fourteen hours ahead of UTC and twelve behind: the two never share a
/// date, so which zone `TODAY` used shows whatever the time is.
const AHEAD: &str = "Pacific/Kiritimati";
const BEHIND: &str = "Etc/GMT+12";

const CURRENT: &str = "(custom:start = null OR custom:start <= TODAY) \
                       AND (custom:end = null OR custom:end >= TODAY)";

fn change(time_zone: Option<&str>, expected_version: i64) -> UpdateWorkspaceSettings {
    UpdateWorkspaceSettings {
        time_zone: Some(time_zone.map(str::to_owned)),
        expected_version,
        ..UpdateWorkspaceSettings::default()
    }
}

fn theme(default_theme: Option<&str>, expected_version: i64) -> UpdateWorkspaceSettings {
    UpdateWorkspaceSettings {
        default_theme: Some(default_theme.map(str::to_owned)),
        expected_version,
        ..UpdateWorkspaceSettings::default()
    }
}

fn lookup(change: Value, expected_version: i64) -> UpdateWorkspaceSettings {
    UpdateWorkspaceSettings {
        address_lookup: Some(Some(change).filter(|change| !change.is_null())),
        expected_version,
        ..UpdateWorkspaceSettings::default()
    }
}

fn contacts_export(change: Value, expected_version: i64) -> UpdateWorkspaceSettings {
    UpdateWorkspaceSettings {
        contacts_export_ios: Some(Some(change).filter(|change| !change.is_null())),
        expected_version,
        ..UpdateWorkspaceSettings::default()
    }
}

/// Allow Add to Contacts (ADR 0052 §2): off by default, turned on and off
/// only by a holder of `contacts.export.manage`, refused with its own code
/// when malformed, and kept apart from the other settings. Returns how
/// many changes succeeded.
async fn add_to_contacts(store: &Arc<dyn ObjectStore>, tenant: Uuid, admin: &ObjectService) -> i64 {
    let member = service(
        store,
        caller(tenant, Uuid::now_v7(), &[], &[Uuid::now_v7()]),
    );
    let exporter_id = Uuid::now_v7();
    let exporter = service(
        store,
        caller(
            tenant,
            exporter_id,
            &[CONTACTS_EXPORT_MANAGE_PERMISSION],
            &[],
        ),
    );
    let others = service(
        store,
        caller(
            tenant,
            Uuid::now_v7(),
            &[
                WORKSPACE_SETTINGS_MANAGE_PERMISSION,
                MAPS_SETTINGS_MANAGE_PERMISSION,
            ],
            &[],
        ),
    );
    let before = admin.workspace_settings().await.expect("read");
    // Off by default.
    assert!(!before.contacts_export_ios);

    // Only `contacts.export.manage` decides: not a member, not
    // `objects.manage`, not the other settings' permissions; and it does
    // not change the others.
    for refused in [
        member
            .update_workspace_settings(contacts_export(json!(true), before.version), context())
            .await,
        admin
            .update_workspace_settings(contacts_export(json!(true), before.version), context())
            .await,
        others
            .update_workspace_settings(contacts_export(json!(true), before.version), context())
            .await,
        exporter
            .update_workspace_settings(lookup(json!({"ios": false}), before.version), context())
            .await,
        exporter
            .update_workspace_settings(
                theme(Some("example.themes:harbour"), before.version),
                context(),
            )
            .await,
    ] {
        assert!(
            matches!(refused, Err(ObjectError::PermissionDenied)),
            "{refused:?}"
        );
    }
    // A holder is told what is missing from an empty change.
    match exporter
        .update_workspace_settings(
            UpdateWorkspaceSettings {
                expected_version: before.version,
                ..UpdateWorkspaceSettings::default()
            },
            context(),
        )
        .await
    {
        Err(error) => assert_eq!(codes(&error), ["settings.nothing_given"]),
        Ok(settings) => panic!("{settings:?}"),
    }
    for bad in [json!("true"), json!(1), json!({"ios": true}), json!([true])] {
        match exporter
            .update_workspace_settings(contacts_export(bad.clone(), before.version), context())
            .await
        {
            Err(ObjectError::Validation(issues)) => {
                assert_eq!(issues.len(), 1, "{bad}");
                assert_eq!(issues[0].field, "contacts_export_ios");
                assert_eq!(issues[0].code, "settings.contacts_export_ios_invalid");
            }
            other => panic!("{bad}: {other:?}"),
        }
    }
    assert!(
        !admin
            .workspace_settings()
            .await
            .expect("read")
            .contacts_export_ios
    );

    // Turned on; every member reads it, and the other settings stay.
    let on = exporter
        .update_workspace_settings(contacts_export(json!(true), before.version), context())
        .await
        .expect("on");
    assert!(on.contacts_export_ios);
    assert_eq!(on.time_zone, before.time_zone);
    assert_eq!(on.default_theme, before.default_theme);
    assert_eq!(on.address_lookup, before.address_lookup);
    assert_eq!(on.version, before.version + 1);
    assert_eq!(on.updated_by, Some(exporter_id));
    assert_eq!(member.workspace_settings().await.expect("read"), on);
    // Other settings changing keep it.
    let zoned = admin
        .update_workspace_settings(change(Some(AHEAD), on.version), context())
        .await
        .expect("zone");
    assert!(zoned.contacts_export_ios);
    // Off again, and null is the default, which is off too.
    let off = exporter
        .update_workspace_settings(contacts_export(json!(false), zoned.version), context())
        .await
        .expect("off");
    assert!(!off.contacts_export_ios);
    let on = exporter
        .update_workspace_settings(contacts_export(json!(true), off.version), context())
        .await
        .expect("on again");
    let reset = exporter
        .update_workspace_settings(contacts_export(Value::Null, on.version), context())
        .await
        .expect("default");
    assert!(!reset.contacts_export_ios);
    assert!(
        !member
            .workspace_settings()
            .await
            .expect("read")
            .contacts_export_ios
    );
    // Leave the zone as the suite found it.
    admin
        .update_workspace_settings(
            change(before.time_zone.as_deref(), reset.version),
            context(),
        )
        .await
        .expect("zone back");
    6
}

/// Address lookup per platform (ADR 0046 §4.3): undecided until a holder
/// of `maps.settings.manage` decides, each platform apart, and kept apart
/// from the other settings. Returns how many changes succeeded.
async fn address_lookup(store: &Arc<dyn ObjectStore>, tenant: Uuid, admin: &ObjectService) -> i64 {
    let member = service(
        store,
        caller(tenant, Uuid::now_v7(), &[], &[Uuid::now_v7()]),
    );
    let mapper_id = Uuid::now_v7();
    let mapper = service(
        store,
        caller(tenant, mapper_id, &[MAPS_SETTINGS_MANAGE_PERMISSION], &[]),
    );
    let themer = service(
        store,
        caller(
            tenant,
            Uuid::now_v7(),
            &[WORKSPACE_SETTINGS_MANAGE_PERMISSION],
            &[],
        ),
    );
    let before = admin.workspace_settings().await.expect("read");
    assert_eq!(before.address_lookup, AddressLookup::default());
    assert_eq!(before.address_lookup.decision("ios"), None);
    // On by default (ADR 0046 §4.3).
    assert!(before.address_lookup.on("ios"));

    // Only `maps.settings.manage` decides: not a member, not
    // `objects.manage`, not `workspace.settings.manage`; and it does not
    // set the theme.
    for refused in [
        member
            .update_workspace_settings(lookup(json!({"ios": true}), before.version), context())
            .await,
        admin
            .update_workspace_settings(lookup(json!({"ios": true}), before.version), context())
            .await,
        themer
            .update_workspace_settings(lookup(json!({"ios": true}), before.version), context())
            .await,
        mapper
            .update_workspace_settings(
                theme(Some("example.themes:harbour"), before.version),
                context(),
            )
            .await,
    ] {
        assert!(
            matches!(refused, Err(ObjectError::PermissionDenied)),
            "{refused:?}"
        );
    }
    // A holder is told what is missing from an empty change.
    match mapper
        .update_workspace_settings(
            UpdateWorkspaceSettings {
                expected_version: before.version,
                ..UpdateWorkspaceSettings::default()
            },
            context(),
        )
        .await
    {
        Err(error) => assert_eq!(codes(&error), ["settings.nothing_given"]),
        Ok(settings) => panic!("{settings:?}"),
    }
    for bad in [
        json!({}),
        json!(true),
        json!({"windows": true}),
        json!({"ios": "on"}),
        json!({"ios": true, "mars": false}),
    ] {
        match mapper
            .update_workspace_settings(lookup(bad.clone(), before.version), context())
            .await
        {
            Err(ObjectError::Validation(issues)) => {
                assert_eq!(issues.len(), 1, "{bad}");
                assert_eq!(issues[0].field, "address_lookup");
                assert_eq!(issues[0].code, "settings.address_lookup_invalid");
            }
            other => panic!("{bad}: {other:?}"),
        }
    }
    assert!(matches!(
        mapper
            .update_workspace_settings(lookup(json!({"ios": true}), before.version + 3), context())
            .await,
        Err(ObjectError::VersionConflict)
    ));

    // Turned on for the iPhone; every member reads it, and the other
    // settings stay.
    let on = mapper
        .update_workspace_settings(lookup(json!({"ios": true}), before.version), context())
        .await
        .expect("on");
    assert_eq!(on.address_lookup.ios, Some(true));
    assert_eq!(on.address_lookup.android, None);
    assert!(on.address_lookup.on("ios"));
    assert_eq!(on.time_zone, before.time_zone);
    assert_eq!(on.default_theme, before.default_theme);
    assert_eq!(on.version, before.version + 1);
    assert_eq!(on.updated_by, Some(mapper_id));
    assert_eq!(member.workspace_settings().await.expect("read"), on);

    // Another platform is decided apart; the iPhone's is kept.
    let web = mapper
        .update_workspace_settings(lookup(json!({"web": false}), on.version), context())
        .await
        .expect("web off");
    assert_eq!(
        (web.address_lookup.ios, web.address_lookup.web),
        (Some(true), Some(false))
    );
    // Saved addresses are decided apart, and the rest is kept.
    assert_eq!(web.address_lookup.saved("ios"), None);
    let web = mapper
        .update_workspace_settings(lookup(json!({"saved_ios": true}), web.version), context())
        .await
        .expect("saved addresses");
    assert_eq!(
        (web.address_lookup.ios, web.address_lookup.web),
        (Some(true), Some(false))
    );
    assert_eq!(web.address_lookup.saved("ios"), Some(true));
    assert_eq!(member.workspace_settings().await.expect("read"), web);
    // Other settings changing keep it.
    let zoned = admin
        .update_workspace_settings(change(Some(AHEAD), web.version), context())
        .await
        .expect("zone");
    assert_eq!(zoned.address_lookup, web.address_lookup);
    // Off, then undecided again for one platform, then for all.
    let off = mapper
        .update_workspace_settings(lookup(json!({"ios": false}), zoned.version), context())
        .await
        .expect("off");
    assert_eq!(off.address_lookup.decision("ios"), Some(false));
    assert!(!off.address_lookup.on("ios"));
    let ask = mapper
        .update_workspace_settings(lookup(json!({"ios": null}), off.version), context())
        .await
        .expect("ios undecided");
    assert_eq!(ask.address_lookup.ios, None);
    assert_eq!(ask.address_lookup.web, Some(false));
    let reset = mapper
        .update_workspace_settings(lookup(Value::Null, ask.version), context())
        .await
        .expect("all undecided");
    assert_eq!(reset.address_lookup, AddressLookup::default());
    assert_eq!(
        admin
            .workspace_settings()
            .await
            .expect("read")
            .address_lookup,
        AddressLookup::default()
    );
    // Leave the zone as the suite found it.
    admin
        .update_workspace_settings(
            change(before.time_zone.as_deref(), reset.version),
            context(),
        )
        .await
        .expect("zone back");
    8
}

/// The workspace's default theme (ADR 0047 §8, §9): any member reads it,
/// only a holder of `workspace.settings.manage` changes it, and it and the
/// time zone change apart. Returns how many changes succeeded.
async fn default_theme(store: &Arc<dyn ObjectStore>, tenant: Uuid, admin: &ObjectService) -> i64 {
    let member = service(
        store,
        caller(tenant, Uuid::now_v7(), &[], &[Uuid::now_v7()]),
    );
    let appearance = Uuid::now_v7();
    let themer = service(
        store,
        caller(
            tenant,
            appearance,
            &[WORKSPACE_SETTINGS_MANAGE_PERMISSION],
            &[],
        ),
    );
    let before = admin.workspace_settings().await.expect("read");
    assert_eq!(before.default_theme, None);

    // Each setting has its own permission: `objects.manage` does not set
    // the theme, and `workspace.settings.manage` does not set the zone.
    for refused in [
        member
            .update_workspace_settings(
                theme(Some("example.themes:harbour"), before.version),
                context(),
            )
            .await,
        admin
            .update_workspace_settings(
                theme(Some("example.themes:harbour"), before.version),
                context(),
            )
            .await,
        themer
            .update_workspace_settings(change(Some(AHEAD), before.version), context())
            .await,
    ] {
        assert!(
            matches!(refused, Err(ObjectError::PermissionDenied)),
            "{refused:?}"
        );
    }
    // A change that gives nothing is refused, and says so only to someone
    // who could change a setting.
    let nothing = || UpdateWorkspaceSettings {
        expected_version: before.version,
        ..UpdateWorkspaceSettings::default()
    };
    assert!(matches!(
        member.update_workspace_settings(nothing(), context()).await,
        Err(ObjectError::PermissionDenied)
    ));
    match themer.update_workspace_settings(nothing(), context()).await {
        Err(error) => assert_eq!(codes(&error), ["settings.nothing_given"]),
        Ok(settings) => panic!("{settings:?}"),
    }
    let long = format!("{}:harbour", "p".repeat(300));
    for bad in [
        "",
        "harbour",
        "example.themes:Harbour",
        "x:y;color:red",
        "<script>:harbour",
        long.as_str(),
    ] {
        match themer
            .update_workspace_settings(theme(Some(bad), before.version), context())
            .await
        {
            Err(ObjectError::Validation(issues)) => {
                assert_eq!(issues.len(), 1, "{bad}");
                assert_eq!(issues[0].field, "default_theme");
                assert_eq!(issues[0].code, "settings.default_theme_invalid");
            }
            other => panic!("{bad}: {other:?}"),
        }
    }
    assert!(matches!(
        themer
            .update_workspace_settings(
                theme(Some("example.themes:harbour"), before.version + 7),
                context()
            )
            .await,
        Err(ObjectError::VersionConflict)
    ));

    // The theme changes and the zone stays; then the zone changes and the
    // theme stays.
    let chosen = themer
        .update_workspace_settings(
            theme(Some("example.themes:harbour"), before.version),
            context(),
        )
        .await
        .expect("default theme");
    assert_eq!(
        chosen.default_theme.as_deref(),
        Some("example.themes:harbour")
    );
    assert_eq!(chosen.time_zone, before.time_zone);
    assert_eq!(chosen.version, before.version + 1);
    assert_eq!(chosen.updated_by, Some(appearance));
    assert_eq!(member.workspace_settings().await.expect("read"), chosen);
    let zoned = admin
        .update_workspace_settings(change(Some(BEHIND), chosen.version), context())
        .await
        .expect("zone");
    assert_eq!(
        zoned.default_theme.as_deref(),
        Some("example.themes:harbour")
    );
    assert_eq!(zoned.time_zone.as_deref(), Some(BEHIND));

    // The built-in theme is the default's default, however it is asked for.
    let original = themer
        .update_workspace_settings(theme(Some("original"), zoned.version), context())
        .await
        .expect("original");
    assert_eq!(original.default_theme, None);
    let again = themer
        .update_workspace_settings(
            theme(Some("example.themes:meadow"), original.version),
            context(),
        )
        .await
        .expect("meadow");
    let cleared = themer
        .update_workspace_settings(theme(None, again.version), context())
        .await
        .expect("cleared");
    assert_eq!(cleared.default_theme, None);
    assert_eq!(cleared.time_zone.as_deref(), Some(BEHIND));
    // Leave the zone as the suite found it.
    admin
        .update_workspace_settings(
            change(before.time_zone.as_deref(), cleared.version),
            context(),
        )
        .await
        .expect("zone back");
    6
}

async fn names(service: &ObjectService, q: &str) -> Vec<String> {
    let result = service
        .query(QueryRequest {
            q: q.into(),
            ..QueryRequest::default()
        })
        .await
        .expect("query");
    let mut names: Vec<String> = result
        .rows
        .iter()
        .filter_map(|row| row.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    names.sort();
    names
}

/// What the formula `TODAY()` gives on the record named Open.
async fn formula_today(service: &ObjectService) -> Value {
    let result = service
        .query(QueryRequest {
            q: "SELECT custom:on FROM custom:member WHERE name = 'Open'".into(),
            ..QueryRequest::default()
        })
        .await
        .expect("query");
    result.rows[0]
        .get("custom:on")
        .cloned()
        .unwrap_or(Value::Null)
}

async fn set_zone(admin: &ObjectService, zone: Option<&str>) {
    let version = admin.workspace_settings().await.expect("read").version;
    admin
        .update_workspace_settings(change(zone, version), context())
        .await
        .expect("zone");
}

/// Returns how many settings changes succeeded, each of which left one
/// audit entry and one event.
pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) -> i64 {
    let administrator = Uuid::now_v7();
    let admin = service(
        &store,
        caller(tenant, administrator, &ADMIN_PERMISSIONS, &[]),
    );
    let member = service(
        &store,
        caller(tenant, Uuid::now_v7(), &[], &[Uuid::now_v7()]),
    );

    // No row: no zone chosen, so the system's is in effect, for any member.
    let default = member.workspace_settings().await.expect("default");
    assert_eq!(default, WorkspaceSettings::default());
    assert_eq!(default.time_zone, None);
    assert_eq!(default.zone(), system_time_zone());

    // Members read but do not change it.
    assert!(matches!(
        member
            .update_workspace_settings(change(Some(AHEAD), 0), context())
            .await,
        Err(ObjectError::PermissionDenied)
    ));
    let long = "A".repeat(65);
    for zone in ["Mars/Olympus", "+01:00", "lisbon", long.as_str()] {
        match admin
            .update_workspace_settings(change(Some(zone), 0), context())
            .await
        {
            Err(ObjectError::Validation(issues)) => {
                assert_eq!(issues.len(), 1);
                assert_eq!(issues[0].field, "time_zone");
                assert_eq!(issues[0].code, "settings.time_zone_invalid");
            }
            other => panic!("{zone}: {other:?}"),
        }
    }
    assert!(matches!(
        admin
            .update_workspace_settings(change(Some(AHEAD), 3), context())
            .await,
        Err(ObjectError::VersionConflict)
    ));

    let first = admin
        .update_workspace_settings(change(Some(" Europe/Lisbon "), 0), context())
        .await
        .expect("first change");
    assert_eq!(first.time_zone.as_deref(), Some("Europe/Lisbon"));
    assert_eq!(first.version, 1);
    assert_eq!(first.updated_by, Some(administrator));
    assert_eq!(member.workspace_settings().await.expect("read"), first);
    // A second administrator who read the default cannot overwrite it.
    assert!(matches!(
        admin
            .update_workspace_settings(change(Some(AHEAD), 0), context())
            .await,
        Err(ObjectError::VersionConflict)
    ));
    let mut changes = 1;

    // Dates, as each zone reads them now. The test takes them a moment
    // before the queries run; a run that crosses midnight in either zone
    // in between would be wrong, which a retry settles.
    let now = Utc::now();
    let today = |zone: &str| Clock::new(now, zone.parse().expect("zone")).today();
    let (ahead, behind) = (today(AHEAD), today(BEHIND));
    assert!(ahead > behind);

    admin
        .create_object(object("member", "Member"), context())
        .await
        .expect("member");
    admin
        .create_object(object("club", "Club"), context())
        .await
        .expect("club");
    for name in ["start", "end"] {
        let mut date = field(name, FieldType::Date);
        date.indexed = true;
        admin
            .create_field("custom:member", date, context())
            .await
            .expect("date");
    }
    let mut seen = field("seen", FieldType::DateTime);
    seen.indexed = true;
    admin
        .create_field("custom:member", seen, context())
        .await
        .expect("date-time");
    let mut on = field("on", FieldType::Formula);
    on.formula = Some("TODAY()".into());
    on.formula_type = Some(FieldType::Date);
    admin
        .create_field("custom:member", on, context())
        .await
        .expect("formula");

    // "Ends ahead" is current until the end of today in the zone ahead;
    // "Ended" stopped the day before that, which the zone behind has not
    // finished yet.
    let record = |name: &'static str, end: chrono::NaiveDate| {
        let admin = admin.clone();
        async move {
            admin
                .create_record(
                    "custom:member",
                    &body(json!({"name": name, "custom:end": end.to_string()})),
                    context(),
                )
                .await
                .expect("member")
        }
    };
    let ends_ahead = record("Ends ahead", ahead).await;
    let ended = record("Ended", ahead - Duration::days(1)).await;
    let open = admin
        .create_record("custom:member", &body(json!({"name": "Open"})), context())
        .await
        .expect("open");

    // A lookup filter with TODAY: only a current member may lead a club.
    let mut leader = field("leader", FieldType::Lookup);
    leader.reference_object = Some("custom:member".into());
    leader.lookup_filter = Some(CURRENT.into());
    admin
        .create_field("custom:club", leader, context())
        .await
        .expect("filtered lookup");
    let lead = |who: &Record| {
        let admin = admin.clone();
        let values = body(json!({"name": "Chess", "custom:leader": who.public_id}));
        async move { admin.create_record("custom:club", &values, context()).await }
    };

    let current = format!("SELECT name FROM custom:member WHERE {CURRENT}");
    let on_today = "SELECT name FROM custom:member WHERE custom:end = TODAY";

    // In the zone ahead, today is `ahead`.
    set_zone(&admin, Some(AHEAD)).await;
    changes += 1;
    assert_eq!(names(&admin, &current).await, ["Ends ahead", "Open"]);
    assert_eq!(names(&admin, on_today).await, ["Ends ahead"]);
    lead(&ends_ahead).await.expect("current in the zone ahead");
    lead(&open).await.expect("no dates is current");
    let error = lead(&ended).await.expect_err("ended in the zone ahead");
    assert_eq!(codes(&error), ["records.lookup_filter_mismatch"]);
    assert_eq!(formula_today(&admin).await, json!(ahead.to_string()));

    // In the zone behind it is still an earlier day: "Ended" is current.
    set_zone(&admin, Some(BEHIND)).await;
    changes += 1;
    assert_eq!(
        names(&admin, &current).await,
        ["Ended", "Ends ahead", "Open"]
    );
    lead(&ended).await.expect("current in the zone behind");
    let expected: Vec<&str> = if behind == ahead - Duration::days(1) {
        vec!["Ended"]
    } else {
        vec![]
    };
    assert_eq!(names(&admin, on_today).await, expected);
    assert_eq!(formula_today(&admin).await, json!(behind.to_string()));

    // A date-time's today runs from local midnight: a record made now was
    // made today in any zone.
    admin
        .update_record(
            "custom:member",
            &open.public_id,
            open.version,
            &body(json!({"custom:seen": now.to_rfc3339()})),
            context(),
        )
        .await
        .expect("seen");
    let seen_today = "SELECT name FROM custom:member WHERE custom:seen = TODAY";
    assert_eq!(names(&admin, seen_today).await, ["Open"]);
    set_zone(&admin, Some(AHEAD)).await;
    changes += 1;
    assert_eq!(names(&admin, seen_today).await, ["Open"]);

    // Back to the system's.
    set_zone(&admin, None).await;
    changes += 1;
    changes += default_theme(&store, tenant, &admin).await;
    changes += address_lookup(&store, tenant, &admin).await;
    changes += add_to_contacts(&store, tenant, &admin).await;
    let cleared = admin.workspace_settings().await.expect("read");
    assert_eq!(cleared.time_zone, None);
    assert_eq!(cleared.zone(), system_time_zone());

    // Other workspaces keep their own.
    let elsewhere = service(
        &store,
        caller(Uuid::now_v7(), Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    assert_eq!(
        elsewhere
            .workspace_settings()
            .await
            .expect("another workspace"),
        WorkspaceSettings::default()
    );
    changes
}
