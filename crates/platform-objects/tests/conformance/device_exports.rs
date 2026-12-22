//! Add to Contacts' audit (ADR 0052 §4) on every backend: a save to the
//! phone's Contacts is recorded as `record.exported_to_device_contacts`,
//! naming the record, the member and the time and never a value; a time in
//! the future is refused; a record the member cannot read is still
//! recorded, as the save happened; and one that does not exist is answered
//! alike with nothing recorded, so the answer never says which exist.

use super::{body, caller, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::device_exports::RECORD_EXPORTED_TO_DEVICE_CONTACTS;
use platform_objects::*;
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

/// The record whose save was recorded and the member who saved it, for
/// the backend to find its one audit entry by.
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

    for (object, record) in [
        ("custom:customer", "no-such-record"),
        ("custom:nothing", ana.public_id.as_str()),
    ] {
        member
            .record_device_contacts_export(object, record, None, context())
            .await
            .expect("answered alike");
    }
    let ahead = member
        .record_device_contacts_export(
            "custom:customer",
            &ana.public_id,
            Some(chrono::Utc::now() + chrono::Duration::days(3)),
            context(),
        )
        .await;
    match ahead {
        Err(ObjectError::Validation(issues)) => {
            assert_eq!(issues[0].code, "device_exports.time_invalid");
        }
        other => panic!("a future time: {other:?}"),
    }
    // Only a replica keeps saves to send.
    assert!(matches!(
        member.device_contacts_exports().await,
        Err(ObjectError::PermissionDenied)
    ));

    // Recorded even after the member has lost access since the save.
    let other_id = Uuid::now_v7();
    let other = service(&store, caller(tenant, other_id, &[], &[role]));
    other
        .record_device_contacts_export("custom:customer", &ana.public_id, None, context())
        .await
        .expect("recorded");
    assert!(matches!(
        other
            .get_record("custom:customer", &ana.public_id, false)
            .await,
        Err(ObjectError::NotFound)
    ));
    assert_eq!(
        RECORD_EXPORTED_TO_DEVICE_CONTACTS,
        "record.exported_to_device_contacts"
    );
    (ana.public_id, other_id)
}
