//! Where one member's records are (ADR 0041 §10).
//!
//! A device that draws records on a map asks here for the name and the
//! coordinates of the few it was told to draw. Everything is read as the
//! member, one record at a time as the record page reads it, so sharing,
//! field-level security and a device's lease decide:
//!
//! - a record the member cannot open is left out, exactly as one that does
//!   not exist;
//! - an object or an address field they cannot read answers `NotFound`;
//! - coordinates are the ones saved with the address. An address without
//!   them has no place: nothing is looked up or guessed from its text.

use crate::model::FieldType;
use crate::service::ObjectService;
use crate::ObjectError;
use serde_json::Value;
use std::fmt;

/// A record the member can open, and where it is if they can read that.
#[derive(Clone, PartialEq)]
pub struct RecordPlace {
    /// The record's public id.
    pub record: String,
    pub name: String,
    /// Latitude and longitude, in degrees.
    pub at: Option<(f64, f64)>,
}

/// Says neither who nor where, wherever it is logged.
impl fmt::Debug for RecordPlace {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecordPlace")
            .field("placed", &self.at.is_some())
            .finish_non_exhaustive()
    }
}

/// The coordinates an address value holds, when both are numbers in range.
pub(crate) fn coordinates(value: Option<&Value>) -> Option<(f64, f64)> {
    let address = value?.as_object()?;
    let latitude = address.get(crate::address::LATITUDE)?.as_f64()?;
    let longitude = address.get(crate::address::LONGITUDE)?.as_f64()?;
    (latitude.is_finite()
        && longitude.is_finite()
        && (-90.0..=90.0).contains(&latitude)
        && (-180.0..=180.0).contains(&longitude))
    .then_some((latitude, longitude))
}

/// Errors that mean the record is not the member's to see, not a fault.
fn not_for_member(error: &ObjectError) -> bool {
    matches!(
        error,
        ObjectError::Validation(_) | ObjectError::NotFound | ObjectError::PermissionDenied
    )
}

impl ObjectService {
    /// The records `ids` of `object_name` that the member can open, in the
    /// order given, each at the coordinates its address field
    /// `address_field` holds.
    pub async fn record_places(
        &self,
        object_name: &str,
        address_field: &str,
        ids: &[String],
    ) -> Result<Vec<RecordPlace>, ObjectError> {
        {
            let mut tx = self.begin().await?;
            let access = self.access(tx.as_mut()).await?;
            let object = tx
                .object_by_api_name(object_name)
                .await?
                .filter(|object| object.is_active() && access.for_object(object.id).read)
                .ok_or(ObjectError::NotFound)?;
            let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
            object
                .field(address_field)
                .filter(|field| {
                    field.is_active()
                        && field.field_type == FieldType::Address
                        && !hidden.contains(address_field)
                })
                .ok_or(ObjectError::NotFound)?;
            tx.commit().await?;
        }
        let mut places = Vec::with_capacity(ids.len());
        for id in ids {
            match self.get_record(object_name, id, false).await {
                Ok(record) => places.push(RecordPlace {
                    at: coordinates(record.values.get(address_field)),
                    record: record.public_id,
                    name: record.name,
                }),
                Err(error) if not_for_member(&error) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(places)
    }
}
