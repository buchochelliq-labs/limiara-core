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
//! - a record whose own address is empty is where the address its map falls
//!   back to is ([`PlaceAddress`]), its job's for a visit. Its own always
//!   wins, also one without coordinates: the other may be another place.
//!   Each place says which of the two it is at;
//! - coordinates are the ones saved with the address. An address without
//!   them has no place: nothing is looked up or guessed from its text.

use crate::model::FieldType;
use crate::record_paths::Reads;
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
    /// The address it is at, or would be: the one its map falls back to
    /// only while the record's own is empty.
    pub path: AddressPath,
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

/// Which address of a record: a field of its own, or one of the record a
/// lookup of it points at. By API names.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AddressPath {
    pub through: Option<String>,
    pub field: String,
}

impl AddressPath {
    pub fn own(field: impl Into<String>) -> Self {
        Self {
            through: None,
            field: field.into(),
        }
    }

    /// One text for the path. No API name holds a `>`.
    pub fn key(&self) -> String {
        match &self.through {
            Some(lookup) => format!("{lookup}>{}", self.field),
            None => self.field.clone(),
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key.split_once('>') {
            Some((lookup, field)) => Self {
                through: Some(lookup.to_owned()),
                field: field.to_owned(),
            },
            None => Self::own(key),
        }
    }

    /// `<field>` or `<lookup>.<field>`, as a manifest names them by short
    /// names, for the plugin `plugin`.
    pub(crate) fn declared(plugin: &str, path: &str) -> Self {
        let name = |short: &str| format!("{plugin}:{short}");
        match path.split_once('.') {
            Some((lookup, field)) => Self {
                through: Some(name(lookup)),
                field: name(field),
            },
            None => Self::own(name(path)),
        }
    }
}

/// Between a record's own address and the one that stands in for it, each
/// an [`AddressPath::key`], in the key a card's map gives and
/// [`ObjectService::record_places`] is handed back. No API name holds it.
const FALLBACK: char = '|';

/// The address a map places a record at: a field of its own and, while that
/// is empty, the one that stands in for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlaceAddress {
    pub(crate) own: String,
    pub(crate) fallback: Option<AddressPath>,
}

impl PlaceAddress {
    fn parse(key: &str) -> Self {
        match key.split_once(FALLBACK) {
            Some((own, fallback)) => Self {
                own: own.to_owned(),
                fallback: Some(AddressPath::from_key(fallback)),
            },
            None => Self {
                own: key.to_owned(),
                fallback: None,
            },
        }
    }

    /// The key [`Self::parse`] reads. Pages hand it back as it is.
    pub(crate) fn key(&self) -> String {
        match &self.fallback {
            Some(fallback) => format!("{}{FALLBACK}{}", self.own, fallback.key()),
            None => self.own.clone(),
        }
    }

    pub(crate) fn paths(self) -> Vec<AddressPath> {
        std::iter::once(AddressPath::own(self.own))
            .chain(self.fallback)
            .collect()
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

impl ObjectService {
    /// The records `ids` of `object_name` that the member can open, in the
    /// order given, each at the coordinates its address holds: `address` is
    /// an address field's API name, or the key a card's map gave.
    pub async fn record_places(
        &self,
        object_name: &str,
        address: &str,
        ids: &[String],
    ) -> Result<Vec<RecordPlace>, ObjectError> {
        let address = PlaceAddress::parse(address);
        let mut reads = Reads::default();
        let described = self
            .described(&mut reads, object_name)
            .await?
            .ok_or(ObjectError::NotFound)?;
        described
            .object
            .field(&address.own)
            .filter(|field| {
                field.is_active()
                    && field.field_type == FieldType::Address
                    && described
                        .access
                        .get(&field.api_name)
                        .is_some_and(|access| access.read)
            })
            .ok_or(ObjectError::NotFound)?;
        let paths = address.paths();
        let mut places = Vec::with_capacity(ids.len());
        for id in ids {
            let record = match self.readable(&mut reads, object_name, id).await {
                Ok(Some(record)) => record,
                Ok(None) | Err(ObjectError::Validation(_)) => continue,
                Err(error) => return Err(error),
            };
            let Some((path, at)) = self.first_address(&mut reads, &record, &paths).await? else {
                continue;
            };
            places.push(RecordPlace {
                record: record.record.public_id.clone(),
                name: record.record.name.clone(),
                at: coordinates(at.as_ref()),
                path,
            });
        }
        Ok(places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maps_address_reads_back_from_its_key() {
        let fallback = AddressPath::declared("example.work", "job.site");
        assert_eq!(fallback.key(), "example.work:job>example.work:site");
        for fallback in [None, Some(fallback)] {
            let address = PlaceAddress {
                own: "example.work:place".to_owned(),
                fallback,
            };
            assert_eq!(PlaceAddress::parse(&address.key()), address);
        }
    }
}
