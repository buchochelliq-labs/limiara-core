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
//!   back to is ([`PlaceAddress`]), its recipient's for a delivery.
//!   Its own always wins, also one without coordinates: the other may be
//!   another place. Each place says which of the two it is at;
//! - coordinates are the ones saved with the address. An address without
//!   them has no place here: nothing is looked up or guessed from its text.
//!
//! A device that looks the text up itself, for its own member and in its
//! own memory only (ADR 0046 §4.4), asks [`ObjectService::record_address`]
//! for one record's address as that member reads it, and whether the record
//! is one of the coming days' that is not finished, or a finished one of today.

use crate::model::{FieldType, ObjectDefinition};
use crate::record_paths::{Described, Readable, Reads};
use crate::service::ObjectService;
use crate::{Clock, ObjectError, Record};
use chrono::{DateTime, Duration, Utc};
use plugin_contract::{DashboardCardDecl, Manifest};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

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
    /// What the address held when that was read.
    pub address: Option<Value>,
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

/// One record's address as its member reads it now.
#[derive(Clone, PartialEq)]
pub struct RecordAddress {
    /// The stored address, coordinates included if it has them.
    pub address: Value,
    /// Whether the record is not finished and is of today, of the coming
    /// days asked about, or still going on.
    pub coming: bool,
    /// Whether the record is finished and of today, by when it starts: one
    /// that a map of the day still shows.
    pub finished_of_today: bool,
}

impl RecordAddress {
    /// The coordinates saved with the address.
    pub fn at(&self) -> Option<(f64, f64)> {
        coordinates(Some(&self.address))
    }
}

/// Says not where, wherever it is logged.
impl fmt::Debug for RecordAddress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RecordAddress")
            .field("coming", &self.coming)
            .field("finished_of_today", &self.finished_of_today)
            .finish_non_exhaustive()
    }
}

/// The fields that say when a record of an object is and how far along it
/// is, as a carried plugin's map or arrival prompt declares them.
#[derive(Default)]
struct Schedule {
    starts: String,
    ends: Option<String>,
    status: Option<String>,
}

fn schedule(plugins: &[&Manifest], object: &str) -> Option<Schedule> {
    let (plugin, short) = object.split_once(':')?;
    let manifest = plugins.iter().find(|manifest| manifest.id == plugin)?;
    let name = |field: &String| format!("{plugin}:{field}");
    let mapped = manifest.dashboard_cards.iter().find_map(|card| {
        let map = card.map.as_ref()?;
        is_from(card, object).then(|| Schedule {
            starts: name(&map.starts),
            ends: map.ends.as_ref().map(name),
            status: Some(name(&map.status)),
        })
    });
    mapped.or_else(|| {
        let prompt = manifest
            .arrival_prompts
            .iter()
            .find(|prompt| prompt.object == short)?;
        Some(Schedule {
            starts: name(&prompt.starts),
            ends: prompt.ends.as_ref().map(name),
            status: None,
        })
    })
}

/// The searches that may end at `path` for a record of `object`: the
/// addresses its plugin's maps and arrival prompts declare before it, in
/// order, then `path`. None for an address neither declares.
fn searched(
    plugins: &[&Manifest],
    object: &ObjectDefinition,
    path: &AddressPath,
) -> Vec<Vec<AddressPath>> {
    let Some((plugin, short)) = object.api_name.split_once(':') else {
        return Vec::new();
    };
    let Some(manifest) = plugins.iter().find(|manifest| manifest.id == plugin) else {
        return Vec::new();
    };
    let prompts = manifest
        .arrival_prompts
        .iter()
        .filter(|prompt| prompt.object == short)
        .map(|prompt| {
            let paths = prompt.address.iter();
            paths
                .map(|path| AddressPath::declared(plugin, path))
                .collect()
        });
    let cards = manifest.dashboard_cards.iter().filter_map(|card| {
        let map = card.map.as_ref()?;
        let paths = std::iter::once(&map.address).chain(&card.address_fallback);
        is_from(card, &object.api_name).then(|| {
            paths
                .map(|path| AddressPath::declared(plugin, path))
                .collect()
        })
    });
    let ends_there = |paths: Vec<AddressPath>| {
        let at = paths.iter().position(|declared| declared == path)?;
        Some(paths[..=at].to_vec())
    };
    prompts.chain(cards).filter_map(ends_there).collect()
}

/// Whether a card lists records of `object`.
fn is_from(card: &DashboardCardDecl, object: &str) -> bool {
    let query = card.query.as_deref().map(crate::query::parse::parse);
    matches!(query, Some(Ok(query)) if query.from.segments == [object])
}

fn instant(value: Option<&Value>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value?.as_str()?)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// When a record is, for a device that looks its address up.
#[derive(Clone, Copy, PartialEq, Eq)]
enum When {
    /// Not finished, and one of the coming days or still going on.
    Coming,
    /// Finished, and started or due to start today.
    FinishedOfToday,
    /// Neither, or the member may not read it.
    Other,
}

/// When `record` is, `days` from today on being the coming ones. A field the
/// member may not read decides nothing for them: without the start or the
/// status, it is neither coming nor of today.
fn when_is(
    schedule: &Schedule,
    definition: &ObjectDefinition,
    hidden: &BTreeSet<String>,
    record: &Record,
    clock: Clock,
    days: i64,
) -> When {
    let read = |key: &str| {
        let field = definition.field(key).filter(|field| field.is_active())?;
        (!hidden.contains(key)).then_some((field, record.values.get(key)))
    };
    let when = |key: &str| read(key).and_then(|(_, value)| instant(value));
    let mut finished = false;
    if let Some(status) = &schedule.status {
        let Some((field, value)) = read(status) else {
            return When::Other;
        };
        finished = value.and_then(Value::as_str).is_some_and(|value| {
            field
                .options
                .iter()
                .any(|option| option.value == value && option.outcome.is_closed())
        });
    }
    let Some(starts) = when(&schedule.starts) else {
        return When::Other;
    };
    let ends = schedule.ends.as_deref().and_then(when);
    let today = clock.today();
    let before = |days| {
        let day = today.checked_add_signed(Duration::days(days));
        starts < clock.start_of(day.unwrap_or(today))
    };
    let begun = starts >= clock.start_of(today);
    if finished {
        if begun && before(1) {
            When::FinishedOfToday
        } else {
            When::Other
        }
    } else if before(days) && (begun || ends.is_some_and(|ends| ends > clock.now)) {
        When::Coming
    } else {
        When::Other
    }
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
                address: at,
                path,
            });
        }
        Ok(places)
    }

    /// Where the record `id` is, as [`Self::record_places`] finds it: which
    /// address, and what that holds. `None` when the member cannot read it.
    pub async fn record_destination(
        &self,
        object_name: &str,
        address: &str,
        id: &str,
    ) -> Result<Option<(AddressPath, Value)>, ObjectError> {
        let mut reads = Reads::default();
        let record = match self.readable(&mut reads, object_name, id).await {
            Ok(Some(record)) => record,
            Ok(None) => return Ok(None),
            Err(error) if not_for_member(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let paths = PlaceAddress::parse(address).paths();
        let found = self.first_address(&mut reads, &record, &paths).await?;
        Ok(found.and_then(|(path, at)| Some((path, at?))))
    }

    /// The address at `path` of the record `id`, as the member reads it at
    /// `now`, and whether the record is one of the `days` from today on that
    /// is not finished, or a finished one of today, by the schedule the
    /// object's plugin declares for its map or its arrival prompt. `None`
    /// when the member cannot read the record or the address, when there is
    /// none, or when `path` is no longer where the record is: an address
    /// that stands in for the record's own does so only while that one is
    /// empty and the member's to read. Only an address one of the plugin's
    /// maps or arrival prompts declares is answered.
    pub async fn record_address(
        &self,
        plugins: &[&Manifest],
        object_name: &str,
        id: &str,
        path: &AddressPath,
        now: DateTime<Utc>,
        days: i64,
    ) -> Result<Option<RecordAddress>, ObjectError> {
        let (object, hidden, zone) = {
            let mut tx = self.begin().await?;
            let access = self.access(tx.as_mut()).await?;
            let Some(object) = tx
                .object_by_api_name(object_name)
                .await?
                .filter(|object| object.is_active() && access.for_object(object.id).read)
            else {
                return Ok(None);
            };
            let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
            let zone = tx.workspace_settings().await?.unwrap_or_default().zone();
            tx.commit().await?;
            (object, hidden, zone)
        };
        let record = match self.get_record(object_name, id, false).await {
            Ok(record) => record,
            Err(error) if not_for_member(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let here = Arc::new(Readable {
            described: Arc::new(Described::hiding(object.clone(), &hidden)),
            record: record.clone(),
        });
        let mut reads = Reads::default();
        let mut address = None;
        for paths in searched(plugins, &object, path) {
            match self.first_address(&mut reads, &here, &paths).await? {
                Some((found, Some(value))) if found == *path => {
                    address = Some(value);
                    break;
                }
                _ => {}
            }
        }
        let Some(address) = address else {
            return Ok(None);
        };
        let when = schedule(plugins, object_name).map_or(When::Other, |schedule| {
            let clock = Clock::new(now, zone);
            when_is(&schedule, &object, &hidden, &record, clock, days)
        });
        Ok(Some(RecordAddress {
            address,
            coming: when == When::Coming,
            finished_of_today: when == When::FinishedOfToday,
        }))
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
