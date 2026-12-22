//! Add to Contacts' audit (ADR 0052 §4) on every backend: a save to the
//! phone's Contacts is recorded as `records.record.exported_to_device_contacts`,
//! naming the record, the member and the time and never a value.
//!
//! - Refused while the workspace does not allow it, but for a save the
//!   device says it made before the setting last changed.
//! - A time older than the longest offline lease is refused; one more than
//!   a day ahead is recorded at the server's time and flagged.
//! - A save sent again with the same id is recorded once.
//! - A member who sends too many in an hour is refused.
//! - A record the member cannot read is still recorded, as the save
//!   happened; one that does not exist is answered alike with nothing
//!   recorded, so the answer never says which exist.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use chrono::{Duration, Utc};
use platform_objects::device_exports::{
    EXPORTS_OFF, EXPORTS_RATE_LIMITED, RATE_MAX, RECORD_EXPORTED_TO_DEVICE_CONTACTS,
};
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

/// Turns Allow Add to Contacts on or off.
async fn allow(store: &Arc<dyn ObjectStore>, tenant: Uuid, on: bool) {
    let settings_admin = service(
        store,
        caller(
            tenant,
            Uuid::now_v7(),
            &[CONTACTS_EXPORT_MANAGE_PERMISSION],
            &[],
        ),
    );
    let version = settings_admin
        .workspace_settings()
        .await
        .expect("settings")
        .version;
    settings_admin
        .update_workspace_settings(
            UpdateWorkspaceSettings {
                contacts_export_ios: Some(Some(json!(on))),
                expected_version: version,
                ..UpdateWorkspaceSettings::default()
            },
            context(),
        )
        .await
        .expect("allowed");
}

/// The record whose saves were recorded and the member who saved it, for
/// the backend to find its two audit entries by: one at the device's time,
/// sent twice, and one whose time was a day ahead, flagged `clock_ahead`.
pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) -> (String, Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    let mut customer = object("customer", "Customer");
    customer.sharing_model = Some(SharingModel::Private);
    admin
        .create_object(customer, context())
        .await
        .expect("object");
    admin
        .create_field(
            "custom:customer",
            field("phone", FieldType::Phone),
            context(),
        )
        .await
        .expect("phone");
    let role = Uuid::now_v7();
    admin
        .set_object_permission(
            "custom:customer",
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
        .expect("grant");
    let member = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    let ana = member
        .create_record(
            "custom:customer",
            &body(json!({"name": "Ana Silva", "custom:phone": "+351912345678"})),
            context(),
        )
        .await
        .expect("record");

    // Off: refused, and nothing recorded.
    let off = member
        .record_device_contacts_export("custom:customer", &ana.public_id, None, None, context())
        .await;
    assert!(
        matches!(off, Err(ObjectError::Conflict(EXPORTS_OFF))),
        "{off:?}"
    );
    allow(&store, tenant, true).await;

    for (object, record) in [
        ("custom:customer", "no-such-record"),
        ("custom:nothing", ana.public_id.as_str()),
    ] {
        member
            .record_device_contacts_export(object, record, None, None, context())
            .await
            .expect("answered alike");
    }
    // A year old: older than any device can keep a save.
    let old = member
        .record_device_contacts_export(
            "custom:customer",
            &ana.public_id,
            None,
            Some(Utc::now() - Duration::days(365)),
            context(),
        )
        .await;
    match old {
        Err(ObjectError::Validation(issues)) => {
            assert_eq!(issues[0].code, "device_exports.time_invalid");
        }
        other => panic!("a year-old time: {other:?}"),
    }
    // Only a replica keeps saves to send.
    assert!(matches!(
        member.device_contacts_exports().await,
        Err(ObjectError::PermissionDenied)
    ));

    // Recorded even after the member has lost access since the save; sent
    // twice with one id, recorded once.
    let other_id = Uuid::now_v7();
    let other = service(&store, caller(tenant, other_id, &[], &[role]));
    let save = Uuid::now_v7();
    for _ in 0..2 {
        other
            .record_device_contacts_export(
                "custom:customer",
                &ana.public_id,
                Some(save),
                Some(Utc::now() - Duration::hours(2)),
                context(),
            )
            .await
            .expect("recorded");
    }
    // A phone's clock three days fast: recorded at the server's time.
    other
        .record_device_contacts_export(
            "custom:customer",
            &ana.public_id,
            None,
            Some(Utc::now() + Duration::days(3)),
            context(),
        )
        .await
        .expect("recorded, flagged");
    assert!(matches!(
        other
            .get_record("custom:customer", &ana.public_id, false)
            .await,
        Err(ObjectError::NotFound)
    ));

    // Flooding: past the limit a member is refused; others are not.
    let flooder = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    for _ in 0..RATE_MAX {
        flooder
            .record_device_contacts_export(
                "custom:customer",
                "no-such-record",
                None,
                None,
                context(),
            )
            .await
            .expect("within the limit");
    }
    let flood = flooder
        .record_device_contacts_export("custom:customer", "no-such-record", None, None, context())
        .await;
    assert!(
        matches!(flood, Err(ObjectError::Conflict(EXPORTS_RATE_LIMITED))),
        "{flood:?}"
    );
    member
        .record_device_contacts_export("custom:customer", "no-such-record", None, None, context())
        .await
        .expect("another member");

    // Turned off again: a save the device made before that is still
    // recorded; one made since is refused.
    let before = Utc::now() - Duration::minutes(1);
    allow(&store, tenant, false).await;
    let late = service(&store, caller(tenant, Uuid::now_v7(), &[], &[role]));
    late.record_device_contacts_export(
        "custom:customer",
        &ana.public_id,
        None,
        Some(before),
        context(),
    )
    .await
    .expect("made while it was on");
    let since = late
        .record_device_contacts_export("custom:customer", &ana.public_id, None, None, context())
        .await;
    assert!(
        matches!(since, Err(ObjectError::Conflict(EXPORTS_OFF))),
        "{since:?}"
    );

    assert_eq!(
        RECORD_EXPORTED_TO_DEVICE_CONTACTS,
        "records.record.exported_to_device_contacts"
    );
    (ana.public_id, other_id)
}

/// Checks every audit entry of saves to Contacts the backend kept after
/// [`run`], as `(target, actor, metadata)`: two by the member who lost
/// access (one per save id, the second at the server's time, flagged), and
/// one made before the setting was turned off, flagged; never a value.
pub fn check_audit(rows: &[(String, String, serde_json::Value)], record: &str, actor: Uuid) {
    assert_eq!(rows.len(), 3, "{rows:?}");
    for (target, _, metadata) in rows {
        assert_eq!(target, &format!("record:{record}"));
        let text = metadata.to_string();
        assert!(
            !text.contains("Ana") && !text.contains("912345678"),
            "{text}"
        );
        let mut keys: Vec<&str> = metadata
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .filter(|key| !matches!(*key, "clock_ahead" | "setting_off"))
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "export_id",
                "exported_at",
                "exported_at_claimed",
                "object",
                "received_at",
                "record"
            ]
        );
    }
    let by_actor: Vec<&serde_json::Value> = rows
        .iter()
        .filter(|(_, actor_id, _)| actor_id == &actor.to_string())
        .map(|(_, _, metadata)| metadata)
        .collect();
    assert_eq!(by_actor.len(), 2, "{rows:?}");
    let ahead: Vec<&&serde_json::Value> = by_actor
        .iter()
        .filter(|metadata| metadata["clock_ahead"] == json!(true))
        .collect();
    assert_eq!(ahead.len(), 1, "{by_actor:?}");
    // Recorded at the server's time, keeping the device's as claimed.
    assert_eq!(ahead[0]["exported_at"], ahead[0]["received_at"]);
    assert_ne!(ahead[0]["exported_at"], ahead[0]["exported_at_claimed"]);
    assert_eq!(
        rows.iter()
            .filter(|(_, _, metadata)| metadata["setting_off"] == json!(true))
            .count(),
        1
    );
}
