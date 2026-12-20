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
        default_theme: None,
        expected_version,
    }
}

fn theme(default_theme: Option<&str>, expected_version: i64) -> UpdateWorkspaceSettings {
    UpdateWorkspaceSettings {
        time_zone: None,
        default_theme: Some(default_theme.map(str::to_owned)),
        expected_version,
    }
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
                theme(Some("platform.themes:tuga"), before.version),
                context(),
            )
            .await,
        admin
            .update_workspace_settings(
                theme(Some("platform.themes:tuga"), before.version),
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
    let long = format!("{}:tuga", "p".repeat(300));
    for bad in [
        "",
        "tuga",
        "platform.themes:Tuga",
        "x:y;color:red",
        "<script>:tuga",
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
                theme(Some("platform.themes:tuga"), before.version + 7),
                context()
            )
            .await,
        Err(ObjectError::VersionConflict)
    ));

    // The theme changes and the zone stays; then the zone changes and the
    // theme stays.
    let chosen = themer
        .update_workspace_settings(
            theme(Some("platform.themes:tuga"), before.version),
            context(),
        )
        .await
        .expect("default theme");
    assert_eq!(
        chosen.default_theme.as_deref(),
        Some("platform.themes:tuga")
    );
    assert_eq!(chosen.time_zone, before.time_zone);
    assert_eq!(chosen.version, before.version + 1);
    assert_eq!(chosen.updated_by, Some(appearance));
    assert_eq!(member.workspace_settings().await.expect("read"), chosen);
    let zoned = admin
        .update_workspace_settings(change(Some(BEHIND), chosen.version), context())
        .await
        .expect("zone");
    assert_eq!(zoned.default_theme.as_deref(), Some("platform.themes:tuga"));
    assert_eq!(zoned.time_zone.as_deref(), Some(BEHIND));

    // The built-in theme is the default's default, however it is asked for.
    let original = themer
        .update_workspace_settings(theme(Some("original"), zoned.version), context())
        .await
        .expect("original");
    assert_eq!(original.default_theme, None);
    let again = themer
        .update_workspace_settings(
            theme(Some("platform.themes:mae"), original.version),
            context(),
        )
        .await
        .expect("mae");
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
