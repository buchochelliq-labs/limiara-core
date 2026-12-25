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
//! a record; [`ObjectService::path_text`] and [`ObjectService::path_value`]
//! read one. Every record on the way is read as the member, through the
//! engine, so sharing, field-level security and a device's lease decide: a
//! step they may not take gives nothing.

use crate::service::ObjectService;
use crate::{
    FieldAccess, FieldDefinition, FieldType, ObjectDefinition, ObjectError, ObjectTx, Record,
};
use serde_json::Value;
use std::collections::BTreeMap;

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
    /// Nothing now, but it follows a related-to field, and none of the
    /// objects that field may point at today has the field: an optional
    /// plugin's objects may not be in service, or the workspace changed
    /// the allowlist. It reads as empty until one has it.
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
    // The objects the path may have reached, each with what is left of it.
    let mut reached = vec![(object.clone(), path)];
    let mut related = false;
    for followed in 0..=MAX_PATH_REFERENCES {
        let mut next = Vec::new();
        for (object, path) in &reached {
            let (first, rest) = split_path(object, path);
            let Some(rest) = rest else {
                if name_allowed && first == "name" {
                    return Ok(PathField::Known(object.name_label.clone()));
                }
                if let Some(field) = object
                    .field(&api_name(object, first))
                    .filter(|field| field.is_active() && allowed(field))
                {
                    return Ok(PathField::Known(field.label.clone()));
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
            related |= reference.field_type == FieldType::RelatedTo;
            let targets = reference
                .reference_object_id
                .iter()
                .chain(&reference.reference_object_ids);
            for target in targets {
                if let Some(target) = tx.object_by_id(*target).await? {
                    next.push((target, rest));
                }
            }
        }
        reached = next;
    }
    Ok(if related {
        PathField::Pending
    } else {
        PathField::Unknown
    })
}

/// A record as the member reads it, with what they may do with each field.
pub(crate) struct Readable {
    pub(crate) record: Record,
    pub(crate) access: BTreeMap<String, FieldAccess>,
    pub(crate) object: ObjectDefinition,
}

impl Readable {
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
        self.object
            .field(&api_name(&self.object, field))
            .filter(|found| found.is_active())
            .filter(|found| {
                self.access
                    .get(&found.api_name)
                    .is_some_and(|access| access.read)
            })
    }
}

/// Where a reference led.
enum Reached {
    /// Nowhere: it is empty, not the member's to read, or holds a record
    /// of an object its field no longer allows.
    Nothing,
    /// To a record this store cannot show the member: one they may not
    /// read or, on a device, one it does not hold.
    Unread,
    Here(Box<Readable>),
}

/// The records reached from one record, by the API names of the references
/// followed, each read once.
#[derive(Default)]
pub(crate) struct Followed(BTreeMap<String, Reached>);

impl Followed {
    /// Whether a reference followed so far led to a record that could not
    /// be read.
    pub(crate) fn unread(&self) -> bool {
        self.0
            .values()
            .any(|reached| matches!(reached, Reached::Unread))
    }
}

impl ObjectService {
    /// A record with its object, both as the caller reads them; `None`
    /// when the caller reads neither.
    pub(crate) async fn readable(
        &self,
        api_name: &str,
        public_id: &str,
    ) -> Result<Option<Readable>, ObjectError> {
        let (object, _, access) = match self.describe_with_field_access(api_name).await {
            Ok(described) => described,
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => return Ok(None),
            Err(error) => return Err(error),
        };
        match self.get_record(api_name, public_id, false).await {
            Ok(record) => Ok(Some(Readable {
                record,
                access,
                object,
            })),
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The record the reference `name` of `from` leads to.
    async fn follow(&self, from: &Readable, name: &str) -> Result<Reached, ObjectError> {
        let Some((field, id)) = from
            .field(name)
            .filter(|field| follows(field))
            .zip(from.text(name))
        else {
            return Ok(Reached::Nothing);
        };
        let object = if field.field_type == FieldType::RelatedTo {
            let Some(target) = self
                .related_targets(&from.object.api_name, std::slice::from_ref(&from.record))
                .await?
                .remove(id)
            else {
                return Ok(Reached::Unread);
            };
            if !field.reference_objects.contains(&target.object) {
                return Ok(Reached::Nothing);
            }
            target.object
        } else {
            match &field.reference_object {
                Some(object) => object.clone(),
                None => return Ok(Reached::Nothing),
            }
        };
        Ok(self
            .readable(&object, id)
            .await?
            .map_or(Reached::Unread, |target| Reached::Here(Box::new(target))))
    }

    /// What `path` reaches from `record`, when the member reads every step
    /// of it and `pick` finds something there.
    async fn path_found<T>(
        &self,
        record: &Readable,
        followed: &mut Followed,
        path: &str,
        pick: impl Fn(&Readable, &str) -> Option<T> + Send,
    ) -> Result<Option<T>, ObjectError> {
        let mut along = String::new();
        let mut rest = path;
        for references in 0..=MAX_PATH_REFERENCES {
            let here: &Readable = if along.is_empty() {
                record
            } else {
                match followed.0.get(&along) {
                    Some(Reached::Here(here)) => here,
                    _ => return Ok(None),
                }
            };
            let (first, second) = split_path(&here.object, rest);
            let Some(second) = second else {
                return Ok(pick(here, first));
            };
            if references == MAX_PATH_REFERENCES {
                break;
            }
            let step = api_name(&here.object, first);
            let next = if along.is_empty() {
                step
            } else {
                format!("{along}.{step}")
            };
            if !followed.0.contains_key(&next) {
                let reached = self.follow(here, first).await?;
                followed.0.insert(next.clone(), reached);
            }
            along = next;
            rest = second;
        }
        Ok(None)
    }

    /// The text `path` reaches from `record`: of a field `allowed` accepts,
    /// or of the record name when `name_allowed`.
    pub(crate) async fn path_text(
        &self,
        record: &Readable,
        followed: &mut Followed,
        path: &str,
        name_allowed: bool,
        allowed: fn(&FieldDefinition) -> bool,
    ) -> Result<Option<String>, ObjectError> {
        self.path_found(record, followed, path, |here, field| {
            let known = (name_allowed && field == "name") || here.field(field).is_some_and(allowed);
            known.then(|| here.text(field).map(str::to_owned)).flatten()
        })
        .await
    }

    /// The record the reference `name` of `record` leads to, if the member
    /// reads it.
    pub(crate) async fn followed<'f>(
        &self,
        record: &Readable,
        followed: &'f mut Followed,
        name: &str,
    ) -> Result<Option<&'f Readable>, ObjectError> {
        let step = api_name(&record.object, name);
        if !followed.0.contains_key(&step) {
            let reached = self.follow(record, name).await?;
            followed.0.insert(step.clone(), reached);
        }
        Ok(match followed.0.get(&step) {
            Some(Reached::Here(here)) => Some(here.as_ref()),
            _ => None,
        })
    }

    /// The first text one of `paths` reaches from `record`, as
    /// [`Self::path_text`] reads each.
    pub(crate) async fn first_path_text(
        &self,
        record: &Readable,
        followed: &mut Followed,
        paths: &[String],
        allowed: fn(&FieldDefinition) -> bool,
    ) -> Result<Option<String>, ObjectError> {
        for path in paths {
            let found = self
                .path_text(record, followed, path, true, allowed)
                .await?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// The first number that can be dialled at one of `paths`, all phone
    /// fields: a leading `+` and digits.
    pub(crate) async fn first_number(
        &self,
        record: &Readable,
        followed: &mut Followed,
        paths: &[String],
    ) -> Result<Option<String>, ObjectError> {
        for path in paths {
            let found = self
                .path_text(record, followed, path, false, |field| {
                    field.field_type == FieldType::Phone
                })
                .await?;
            if let Some(number) = found.as_deref().and_then(crate::action_messages::dialable) {
                return Ok(Some(number));
            }
        }
        Ok(None)
    }

    /// The address `path` reaches from `record`.
    pub(crate) async fn path_address(
        &self,
        record: &Readable,
        followed: &mut Followed,
        path: &str,
    ) -> Result<Option<Value>, ObjectError> {
        self.path_found(record, followed, path, |here, field| {
            here.field(field)
                .filter(|found| found.field_type == FieldType::Address)
                .and_then(|_| here.value(field))
                .cloned()
        })
        .await
    }
}
