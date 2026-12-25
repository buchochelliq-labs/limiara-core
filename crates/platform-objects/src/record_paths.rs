//! Paths from a record to a field, read as the member (ADR 0041 §8, §9).
//!
//! A path names a field of a record, or follows at most
//! [`MAX_PATH_REFERENCES`] of its references and names a field of the
//! record they lead to: `client_phone`, `job.client_phone`,
//! `job.customer.telephone`. A reference is a lookup, a master-detail or a
//! related-to field; a related-to field is followed only to the objects
//! its allowlist names, whichever of them the record it holds is of.
//!
//! A segment is a field's API name, or its short name when it has the
//! namespace of the object it is on, so a path through a related-to field
//! names the field each of its objects calls by that short name.
//!
//! [`find_path`] says whether a path names a field at all, without reading
//! a record; [`ObjectService::path_text`] and
//! [`ObjectService::first_address`] read one. Every record on the way is
//! read as the member, through the engine, so sharing, field-level security
//! and a device's lease decide: a step they may not take gives nothing.
//!
//! One answer reads many records that lead to the same few, a day's visits
//! to one job or one customer: [`Reads`] keeps what it has read, for that
//! answer and that member alone.

use crate::record_calls::RecordCall;
use crate::record_places::AddressPath;
use crate::service::ObjectService;
use crate::{
    FieldAccess, FieldDefinition, FieldType, ObjectDefinition, ObjectError, ObjectTx, Record,
};
use plugin_contract::calls::CallNumberDecl;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// References one path may follow.
pub(crate) const MAX_PATH_REFERENCES: usize = 2;

/// Whether a reference field can be followed to a record.
pub(crate) fn follows(field: &FieldDefinition) -> bool {
    match field.field_type {
        FieldType::Lookup | FieldType::MasterDetail => field.reference_object_id.is_some(),
        FieldType::RelatedTo => true,
        _ => false,
    }
}

/// A path segment as a field's API name on `object`: itself when it is
/// one, or the record name; else the short name in the object's namespace.
pub(crate) fn api_name(object: &ObjectDefinition, segment: &str) -> String {
    if segment == "name" || segment.contains(':') {
        return segment.to_owned();
    }
    match object.api_name.split_once(':') {
        Some((namespace, _)) => format!("{namespace}:{segment}"),
        None => segment.to_owned(),
    }
}

/// A path's first reference field, if it has one, and the rest, read
/// against `object`. `job.client_name`, `job.example.loyalty:tier` and
/// `example.tracker:job.example.tracker:client_name` are all a reference
/// and a field. Namespaces hold dots, so only the object's own fields say
/// where the reference ends: the path is one field when it names one, and
/// otherwise splits after the first prefix that names a reference field.
pub(crate) fn split_path<'a>(
    object: &ObjectDefinition,
    path: &'a str,
) -> (&'a str, Option<&'a str>) {
    if path == "name" || object.field(&api_name(object, path)).is_some() {
        return (path, None);
    }
    for (dot, _) in path.match_indices('.') {
        let first = &path[..dot];
        if object.field(&api_name(object, first)).is_some_and(follows) {
            return (first, Some(&path[dot + 1..]));
        }
    }
    (path, None)
}

/// What a path names, by the definitions alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PathField {
    /// A field, or the record name: its label.
    Known(String),
    /// Nothing now: it leads to a field of an object that is not in service,
    /// or through a related-to field none of whose objects has the field
    /// today, since an optional plugin's may not be there yet. It reads as
    /// empty until one has it.
    Pending,
    Unknown,
}

/// What `path` names from `object`: a field `allowed` accepts, or the
/// record name when `name_allowed`.
pub(crate) async fn find_path(
    tx: &mut dyn ObjectTx,
    object: &ObjectDefinition,
    path: &str,
    name_allowed: bool,
    allowed: fn(&FieldDefinition) -> bool,
) -> Result<PathField, ObjectError> {
    // The objects the path may have reached, whether each is in service,
    // and what is left of the path there.
    let mut reached = vec![(object.clone(), true, path)];
    let mut pending = false;
    for followed in 0..=MAX_PATH_REFERENCES {
        let mut next = Vec::new();
        for (object, in_service, path) in &reached {
            let (first, rest) = split_path(object, path);
            let Some(rest) = rest else {
                let found = if name_allowed && first == "name" {
                    Some(&object.name_label)
                } else {
                    object
                        .field(&api_name(object, first))
                        .filter(|field| field.is_active() && allowed(field))
                        .map(|field| &field.label)
                };
                match found {
                    Some(label) if *in_service => return Ok(PathField::Known(label.clone())),
                    found => pending |= found.is_some(),
                }
                continue;
            };
            if followed == MAX_PATH_REFERENCES {
                return Ok(PathField::Unknown);
            }
            let Some(reference) = object
                .field(&api_name(object, first))
                .filter(|field| field.is_active())
            else {
                continue;
            };
            pending |= reference.field_type == FieldType::RelatedTo;
            let targets = reference
                .reference_object_id
                .iter()
                .chain(&reference.reference_object_ids);
            for target in targets {
                if let Some(target) = tx.object_by_id(*target).await? {
                    let in_service = *in_service && target.is_active();
                    next.push((target, in_service, rest));
                }
            }
        }
        reached = next;
    }
    Ok(if pending {
        PathField::Pending
    } else {
        PathField::Unknown
    })
}

/// An object as the member reads it, with what they may do with each of its
/// fields: the hidden ones are still in `access`.
pub(crate) struct Described {
    pub(crate) object: ObjectDefinition,
    pub(crate) access: BTreeMap<String, FieldAccess>,
}

impl Described {
    /// `object` for a member from whom `hidden` is hidden.
    pub(crate) fn hiding(object: ObjectDefinition, hidden: &BTreeSet<String>) -> Self {
        let access = object
            .fields
            .iter()
            .map(|field| {
                let read = !hidden.contains(&field.api_name);
                (field.api_name.clone(), FieldAccess { read, edit: false })
            })
            .collect();
        Self { object, access }
    }
}

/// A record as the member reads it.
pub(crate) struct Readable {
    pub(crate) record: Record,
    pub(crate) described: Arc<Described>,
}

impl Readable {
    pub(crate) fn object(&self) -> &ObjectDefinition {
        &self.described.object
    }

    /// A field's text, when the member reads the field and it holds some.
    pub(crate) fn text(&self, field: &str) -> Option<&str> {
        let text = if field == "name" {
            Some(self.record.name.as_str())
        } else {
            self.value(field).and_then(Value::as_str)
        };
        text.filter(|text| !text.trim().is_empty())
    }

    /// A field's value, when the member reads the field and it holds one.
    fn value(&self, field: &str) -> Option<&Value> {
        self.field(field)
            .and_then(|found| self.record.values.get(&found.api_name))
            .filter(|value| !value.is_null())
    }

    /// A field the member reads, by its name in a path.
    pub(crate) fn field(&self, field: &str) -> Option<&FieldDefinition> {
        self.object()
            .field(&api_name(self.object(), field))
            .filter(|found| found.is_active())
            .filter(|found| !self.hides(&found.api_name))
    }

    /// Whether the object has the field `api_name`, and the member may not
    /// read it.
    fn hides(&self, api_name: &str) -> bool {
        self.described
            .access
            .get(api_name)
            .is_some_and(|access| !access.read)
    }

    /// Whether the object has a field of this name in a path, hidden from
    /// the member or not.
    pub(crate) fn has(&self, field: &str) -> bool {
        self.described
            .access
            .contains_key(&api_name(self.object(), field))
    }

    /// What one of the record's own address fields says.
    fn address(&self, field: &str) -> OwnAddress<'_> {
        let is_address = self
            .field(field)
            .is_some_and(|found| found.field_type == FieldType::Address);
        if self.hides(&api_name(self.object(), field)) {
            OwnAddress::Hidden
        } else if let Some(value) = self.value(field).filter(|_| is_address) {
            OwnAddress::At(value)
        } else {
            OwnAddress::Empty
        }
    }
}

/// An address field of a record, as the member reads it.
enum OwnAddress<'a> {
    /// They may not read it, so not even whether it is empty.
    Hidden,
    Empty,
    At(&'a Value),
}

/// The objects and records one answer has read, each once, as one member:
/// made for the answer and dropped with it, never kept between two or
/// shared between members.
#[derive(Default)]
pub(crate) struct Reads {
    objects: BTreeMap<String, Option<Arc<Described>>>,
    /// By object and public id; `None` for one the member may not read.
    records: BTreeMap<(String, String), Option<Arc<Readable>>>,
    /// The object of each related-to field's target, by its public id.
    related: BTreeMap<String, Option<String>>,
    unread: bool,
}

impl Reads {
    /// Whether a reference followed so far led to a record that could not
    /// be read: one the member may not see or, on a device, one it does not
    /// hold.
    pub(crate) fn unread(&self) -> bool {
        self.unread
    }
}

impl ObjectService {
    /// An object as the caller reads it; `None` when they do not.
    pub(crate) async fn described(
        &self,
        reads: &mut Reads,
        api_name: &str,
    ) -> Result<Option<Arc<Described>>, ObjectError> {
        if let Some(known) = reads.objects.get(api_name) {
            return Ok(known.clone());
        }
        let described = match self.describe_with_field_access(api_name).await {
            Ok((object, may, access)) if may.read => Some(Arc::new(Described { object, access })),
            Ok(_) | Err(ObjectError::NotFound | ObjectError::PermissionDenied) => None,
            Err(error) => return Err(error),
        };
        reads.objects.insert(api_name.to_owned(), described.clone());
        Ok(described)
    }

    /// A record with its object, both as the caller reads them; `None`
    /// when the caller reads neither.
    pub(crate) async fn readable(
        &self,
        reads: &mut Reads,
        api_name: &str,
        public_id: &str,
    ) -> Result<Option<Arc<Readable>>, ObjectError> {
        let key = (api_name.to_owned(), public_id.to_owned());
        if let Some(known) = reads.records.get(&key) {
            return Ok(known.clone());
        }
        let Some(described) = self.described(reads, api_name).await? else {
            return Ok(None);
        };
        let record = match self.get_record(api_name, public_id, false).await {
            Ok(record) => Some(Arc::new(Readable { record, described })),
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => None,
            Err(error) => return Err(error),
        };
        reads.records.insert(key, record.clone());
        Ok(record)
    }

    /// The record the reference `name` of `from` leads to, if the member
    /// reads it. Nothing when the reference is empty, not theirs to read, or
    /// holds a record of an object its field no longer allows.
    pub(crate) async fn follow(
        &self,
        reads: &mut Reads,
        from: &Readable,
        name: &str,
    ) -> Result<Option<Arc<Readable>>, ObjectError> {
        let Some((field, id)) = from
            .field(name)
            .filter(|field| follows(field))
            .zip(from.text(name))
        else {
            return Ok(None);
        };
        let object = if field.field_type == FieldType::RelatedTo {
            if !reads.related.contains_key(id) {
                let target = self
                    .related_targets(&from.object().api_name, std::slice::from_ref(&from.record))
                    .await?
                    .remove(id)
                    .map(|target| target.object);
                reads.related.insert(id.to_owned(), target);
            }
            let Some(object) = reads.related.get(id).cloned().flatten() else {
                reads.unread = true;
                return Ok(None);
            };
            if !field.reference_objects.contains(&object) {
                return Ok(None);
            }
            object
        } else {
            match &field.reference_object {
                Some(object) => object.clone(),
                None => return Ok(None),
            }
        };
        let found = self.readable(reads, &object, id).await?;
        reads.unread |= found.is_none();
        Ok(found)
    }

    /// The record `path` ends on, and the name of its field there, when the
    /// member reads every record on the way.
    async fn path_end<'p>(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        path: &'p str,
    ) -> Result<Option<(Arc<Readable>, &'p str)>, ObjectError> {
        let mut here = record.clone();
        let mut rest = path;
        for references in 0..=MAX_PATH_REFERENCES {
            let (first, second) = split_path(here.object(), rest);
            let Some(second) = second else {
                return Ok(Some((here, first)));
            };
            if references == MAX_PATH_REFERENCES {
                break;
            }
            let Some(next) = self.follow(reads, &here, first).await? else {
                return Ok(None);
            };
            here = next;
            rest = second;
        }
        Ok(None)
    }

    /// The text `path` reaches from `record`: of a field `allowed` accepts,
    /// or of the record name when `name_allowed`.
    pub(crate) async fn path_text(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        path: &str,
        name_allowed: bool,
        allowed: fn(&FieldDefinition) -> bool,
    ) -> Result<Option<String>, ObjectError> {
        let end = self.path_end(reads, record, path).await?;
        Ok(end.and_then(|(here, field)| {
            let known = (name_allowed && field == "name") || here.field(field).is_some_and(allowed);
            known.then(|| here.text(field).map(str::to_owned)).flatten()
        }))
    }

    /// Whether the object `path` ends on has the field it names, hidden from
    /// the member or not; `None` when they do not read the record it is on.
    pub(crate) async fn path_exists(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        path: &str,
    ) -> Result<Option<bool>, ObjectError> {
        let end = self.path_end(reads, record, path).await?;
        Ok(end.map(|(here, field)| here.has(field)))
    }

    /// The first text one of `paths` reaches from `record`, as
    /// [`Self::path_text`] reads each.
    pub(crate) async fn first_path_text(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        paths: &[String],
        allowed: fn(&FieldDefinition) -> bool,
    ) -> Result<Option<String>, ObjectError> {
        for path in paths {
            let found = self.path_text(reads, record, path, true, allowed).await?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// The first number that can be dialled at one of `paths`, all phone
    /// fields: its place among them, and a leading `+` and digits.
    pub(crate) async fn first_number<'p>(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        paths: impl IntoIterator<Item = &'p String> + Send,
    ) -> Result<Option<(usize, String)>, ObjectError> {
        let paths: Vec<&String> = paths.into_iter().collect();
        for (place, path) in paths.into_iter().enumerate() {
            let phone = |field: &FieldDefinition| field.field_type == FieldType::Phone;
            let found = self.path_text(reads, record, path, false, phone).await?;
            if let Some(number) = found.as_deref().and_then(crate::action_messages::dialable) {
                return Ok(Some((place, number)));
            }
        }
        Ok(None)
    }

    /// The first of `numbers` the member reads, and whose it is.
    pub(crate) async fn first_call(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        numbers: &[CallNumberDecl],
    ) -> Result<Option<RecordCall>, ObjectError> {
        let phones = numbers.iter().map(|number| &number.phone);
        let Some((place, number)) = self.first_number(reads, record, phones).await? else {
            return Ok(None);
        };
        let name = match numbers.get(place).and_then(|number| number.name.as_deref()) {
            Some(path) => {
                let text = |field: &FieldDefinition| {
                    matches!(
                        field.field_type,
                        FieldType::Text | FieldType::Email | FieldType::Phone
                    )
                };
                self.path_text(reads, record, path, true, text).await?
            }
            None => None,
        };
        Ok(Some(RecordCall { number, name }))
    }

    /// Where a record is, the one rule every card, map and prompt follows:
    /// at the first of `paths` that holds an address. One the member may not
    /// read ends the search, since what comes after it would tell that it is
    /// empty, or be another place. Answers the path it stopped at, or the
    /// first when all are empty, with the address if there is one to show.
    pub(crate) async fn first_address(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        paths: &[AddressPath],
    ) -> Result<Option<(AddressPath, Option<Value>)>, ObjectError> {
        for path in paths {
            let here = match &path.through {
                None => record.clone(),
                Some(lookup) if record.hides(&api_name(record.object(), lookup)) => {
                    return Ok(Some((path.clone(), None)));
                }
                Some(lookup) => match self.follow(reads, record, lookup).await? {
                    Some(here) => here,
                    None if record.text(lookup).is_none() => continue,
                    None => return Ok(Some((path.clone(), None))),
                },
            };
            match here.address(&path.field) {
                OwnAddress::Hidden => return Ok(Some((path.clone(), None))),
                OwnAddress::At(value) => return Ok(Some((path.clone(), Some(value.clone())))),
                OwnAddress::Empty => {}
            }
        }
        Ok(paths.first().map(|path| (path.clone(), None)))
    }
}
