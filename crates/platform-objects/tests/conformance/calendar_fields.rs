//! An object's calendar fields set by an administrator on every backend
//! (ADR 0041 §4): the start is one of its active date or date-time fields,
//! the end another of the start's type, clearing the start clears the end,
//! the fields cannot be deleted while named, a plugin's objects keep the
//! plugin's, and replica definitions carry them.

use super::{caller, codes, context, field, object, service, ADMIN_PERMISSIONS};
use platform_objects::replica_definitions::RemoteObject;
use platform_objects::*;
use std::sync::Arc;
use uuid::Uuid;

const BOOKING: &str = "custom:booking";
const STARTS: &str = "custom:starts";
const ENDS: &str = "custom:ends";
const DUE: &str = "custom:due";
const NOTE: &str = "custom:note";

fn update(version: i64, start: Option<Option<&str>>, end: Option<Option<&str>>) -> UpdateObject {
    UpdateObject {
        calendar_start: start.map(|field| field.map(str::to_owned)),
        calendar_end: end.map(|field| field.map(str::to_owned)),
        path_field: None,
        name_from: None,
        name_auto: None,
        expected_version: version,
        label: None,
        plural_label: None,
        description: None,
        name_label: None,
        sharing_model: None,
        grant_hierarchy: None,
        track_history: None,
        searchable: None,
        in_navigation: None,
        notes_enabled: None,
    }
}

pub async fn run(store: Arc<dyn ObjectStore>, tenant: Uuid) {
    let admin = service(
        &store,
        caller(tenant, Uuid::now_v7(), &ADMIN_PERMISSIONS, &[]),
    );
    admin
        .create_object(object("booking", "Booking"), context())
        .await
        .expect("booking object");
    for (name, field_type) in [
        ("starts", FieldType::DateTime),
        ("ends", FieldType::DateTime),
        ("due", FieldType::Date),
        ("note", FieldType::Text),
    ] {
        admin
            .create_field(BOOKING, field(name, field_type), context())
            .await
            .expect("a field");
    }
    let version = |admin: &ObjectService| {
        let admin = admin.clone();
        async move { admin.describe(BOOKING).await.expect("describe").0.version }
    };
    let (booking, _) = admin.describe(BOOKING).await.expect("describe");
    assert_eq!((booking.calendar_start, booking.calendar_end), (None, None));

    // --- What may be chosen ------------------------------------------------
    for (start, end, invalid) in [
        (Some(NOTE), None, "calendar_start"),
        (Some("custom:missing"), None, "calendar_start"),
        (None, Some(ENDS), "calendar_end"),
        (Some(STARTS), Some(STARTS), "calendar_end"),
        (Some(STARTS), Some(DUE), "calendar_end"),
        (Some(STARTS), Some(NOTE), "calendar_end"),
    ] {
        let refused = admin
            .update_object(
                BOOKING,
                update(version(&admin).await, Some(start), Some(end)),
                context(),
            )
            .await
            .expect_err("a calendar field that does not fit");
        assert!(
            codes(&refused).contains(&"objects.calendar_field_invalid"),
            "{start:?} {end:?}"
        );
        let ObjectError::Validation(issues) = refused else {
            panic!("a validation error");
        };
        assert_eq!(issues[0].field, invalid, "{start:?} {end:?}");
    }

    // A date start alone, for entries that last all day.
    let booking = admin
        .update_object(
            BOOKING,
            update(version(&admin).await, Some(Some(DUE)), None),
            context(),
        )
        .await
        .expect("a date start");
    assert_eq!(
        (
            booking.calendar_start.as_deref(),
            booking.calendar_end.as_deref()
        ),
        (Some(DUE), None)
    );

    // A start and its end.
    let booking = admin
        .update_object(
            BOOKING,
            update(booking.version, Some(Some(STARTS)), Some(Some(ENDS))),
            context(),
        )
        .await
        .expect("a start and an end");
    let (described, _) = admin.describe(BOOKING).await.expect("describe");
    assert_eq!(described.calendar_start.as_deref(), Some(STARTS), "stored");
    assert_eq!(described.calendar_end.as_deref(), Some(ENDS), "stored");

    // Leaving them out of an update keeps them; changing the start alone
    // keeps an end that still fits it.
    let booking = admin
        .update_object(BOOKING, update(booking.version, None, None), context())
        .await
        .expect("an update that leaves them out");
    assert_eq!(booking.calendar_end.as_deref(), Some(ENDS));
    let refused = admin
        .update_object(
            BOOKING,
            update(booking.version, Some(Some(DUE)), None),
            context(),
        )
        .await
        .expect_err("a date start with a date-time end kept");
    assert!(codes(&refused).contains(&"objects.calendar_field_invalid"));

    // Replica definitions carry them, so a phone's calendar uses them.
    let remote = RemoteObject::from_definition(&described, AccessFlags::default(), None);
    assert_eq!(remote.calendar_start.as_deref(), Some(STARTS));
    assert_eq!(remote.calendar_end.as_deref(), Some(ENDS));

    // The fields cannot go while they are named.
    for name in [STARTS, ENDS] {
        let field = described.field(name).expect("field").clone();
        assert!(
            matches!(
                admin
                    .delete_field(BOOKING, name, field.version, context())
                    .await,
                Err(ObjectError::Conflict("objects.field_in_use"))
            ),
            "{name}"
        );
    }

    // Clearing the start clears the end, and the fields can then go.
    let booking = admin
        .update_object(
            BOOKING,
            update(booking.version, Some(None), None),
            context(),
        )
        .await
        .expect("no calendar fields");
    assert_eq!((booking.calendar_start, booking.calendar_end), (None, None));
    let ends = described.field(ENDS).expect("ends").clone();
    admin
        .delete_field(BOOKING, ENDS, ends.version, context())
        .await
        .expect("a field that is no longer the end");

    // A member who may not manage objects cannot choose them.
    let member = service(&store, caller(tenant, Uuid::now_v7(), &[], &[]));
    assert!(matches!(
        member
            .update_object(
                BOOKING,
                update(booking.version, Some(Some(STARTS)), None),
                context()
            )
            .await,
        Err(ObjectError::PermissionDenied)
    ));
}
