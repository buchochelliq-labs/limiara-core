//! The values of the two field types that hold files, `photos` and
//! `signature` (ADR 0055 §§1, 2 and 8).
//!
//! A value holds references: which file, its hash, its size and its caption
//! or signer. Only the engine writes one, when a file is added or put back
//! ([`crate::file_fields`]). What anyone sends with an ordinary save is
//! read here against what the field holds, and can only reorder, caption or
//! drop those.

use crate::{FieldDefinition, FieldType, ValidationIssue};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use uuid::Uuid;

/// The photos a field holds at most, unless it declares another number.
pub const PHOTOS_DEFAULT_MAX: usize = 20;
/// The most a field may declare, in its `max_length`.
pub const PHOTOS_LIMIT: i32 = 50;
/// The characters of a caption, and of a signer's name.
pub const CAPTION_MAX: usize = 255;

/// The value names a file the field does not hold.
pub const FILE_UNKNOWN: &str = "records.file_unknown";
/// The value is not one the field can take.
pub const FILE_INVALID: &str = "records.file_invalid";
/// A caption or a signer's name that cannot be kept.
pub const FILE_TEXT_INVALID: &str = "records.file_text_invalid";

fn issue(field: &FieldDefinition, code: &'static str, detail: &str) -> ValidationIssue {
    ValidationIssue::new(field.api_name.clone(), code, detail)
}

/// How many photos the field holds at most.
pub fn photos_max(field: &FieldDefinition) -> usize {
    field
        .max_length
        .and_then(|max| usize::try_from(max).ok())
        .unwrap_or(PHOTOS_DEFAULT_MAX)
}

/// The references in a value, a signature's being its only one.
pub(crate) fn references(value: Option<&Value>) -> Vec<&Map<String, Value>> {
    match value {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_object).collect(),
        Some(Value::Object(one)) => vec![one],
        _ => Vec::new(),
    }
}

/// The file a reference names.
pub(crate) fn file_id(reference: &Map<String, Value>) -> Option<Uuid> {
    // Only as the engine writes it, so one file has one spelling.
    let text = reference.get("id")?.as_str()?;
    Uuid::parse_str(text)
        .ok()
        .filter(|id| id.to_string() == text)
}

/// The reference to `file` in a value, if it holds one.
pub(crate) fn reference(value: Option<&Value>, file: Uuid) -> Option<&Map<String, Value>> {
    references(value)
        .into_iter()
        .find(|reference| file_id(reference) == Some(file))
}

/// A caption or a signer's name as it is kept; `None` when it is blank.
pub(crate) fn short_text(text: &str) -> Result<Option<String>, &'static str> {
    let text = text.trim();
    if text.chars().count() > CAPTION_MAX {
        return Err("use at most 255 characters");
    }
    if text.chars().any(char::is_control) {
        return Err("use printable characters");
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// What an ordinary save makes of `raw` sent for a field that now holds
/// `held`. Each photo may be sent as it was read, or as its `id` with an
/// optional `caption`; a caption not sent stays as it is, and null or blank
/// removes it. A signature can be sent as it was read, which changes
/// nothing, or as null, which removes it.
pub(crate) fn given(
    field: &FieldDefinition,
    held: Option<&Value>,
    raw: &Value,
) -> Result<Option<Value>, ValidationIssue> {
    if raw.is_null() {
        return Ok(None);
    }
    let unknown = || {
        issue(
            field,
            FILE_UNKNOWN,
            "this field does not hold that file; add a file through its own route",
        )
    };
    let invalid = |detail| issue(field, FILE_INVALID, detail);
    if field.field_type == FieldType::Signature {
        let raw = raw
            .as_object()
            .ok_or_else(|| invalid("send the signature as it was read, or null"))?;
        let held = file_id(raw)
            .and_then(|id| reference(held, id))
            .ok_or_else(unknown)?;
        if held != raw {
            return Err(invalid("a signature cannot be edited"));
        }
        return Ok(Some(Value::Object(held.clone())));
    }
    let items = raw
        .as_array()
        .ok_or_else(|| invalid("send a list of photos"))?;
    let mut seen = BTreeSet::new();
    let mut photos = Vec::new();
    for item in items {
        let item = item
            .as_object()
            .ok_or_else(|| invalid("send each photo with its id"))?;
        let id = file_id(item).ok_or_else(unknown)?;
        let mut photo = reference(held, id).ok_or_else(unknown)?.clone();
        if !seen.insert(id) {
            return Err(invalid("name each photo once"));
        }
        for (key, value) in item {
            if key != "caption" && photo.get(key) != Some(value) {
                return Err(invalid("only a photo's caption can be changed"));
            }
        }
        match item.get("caption") {
            None => {}
            Some(Value::Null) => {
                photo.remove("caption");
            }
            Some(Value::String(caption)) => match short_text(caption) {
                Ok(Some(caption)) => {
                    photo.insert("caption".into(), Value::String(caption));
                }
                Ok(None) => {
                    photo.remove("caption");
                }
                Err(detail) => return Err(issue(field, FILE_TEXT_INVALID, detail)),
            },
            Some(_) => return Err(invalid("a caption is text")),
        }
        photos.push(Value::Object(photo));
    }
    Ok((!photos.is_empty()).then_some(Value::Array(photos)))
}

/// What history keeps of a change to a list of photos, in place of the
/// whole list before and after: which files, by id and hash, were added or
/// removed, which captions changed, and the new order when the photos that
/// stayed are in another.
pub(crate) fn difference(before: Option<&Value>, after: Option<&Value>) -> Value {
    let (before, after) = (references(before), references(after));
    let named = |reference: &Map<String, Value>| json!({"id": reference.get("id"), "sha256": reference.get("sha256")});
    let ids = |list: &[&Map<String, Value>]| -> Vec<Uuid> {
        list.iter().filter_map(|one| file_id(one)).collect()
    };
    let (ids_before, ids_after) = (ids(&before), ids(&after));
    let missing_from = |list: &[&Map<String, Value>], other: &[Uuid]| -> Vec<Value> {
        list.iter()
            .filter(|one| file_id(one).is_none_or(|id| !other.contains(&id)))
            .map(|one| named(one))
            .collect()
    };
    let mut change = Map::new();
    let mut insert = |key: &str, values: Vec<Value>| {
        if !values.is_empty() {
            change.insert(key.to_owned(), Value::Array(values));
        }
    };
    insert("added", missing_from(&after, &ids_before));
    insert("removed", missing_from(&before, &ids_after));
    let captions = after
        .iter()
        .filter_map(|now| {
            let id = file_id(now)?;
            let then = before.iter().find(|one| file_id(one) == Some(id))?;
            let (from, to) = (then.get("caption"), now.get("caption"));
            (from != to).then(|| json!({"id": id, "from": from, "to": to}))
        })
        .collect();
    insert("captions", captions);
    let kept = |list: &[Uuid], other: &[Uuid]| -> Vec<Uuid> {
        list.iter()
            .copied()
            .filter(|id| other.contains(id))
            .collect()
    };
    if kept(&ids_before, &ids_after) != kept(&ids_after, &ids_before) {
        insert("order", ids_after.iter().map(|id| json!(id)).collect());
    }
    Value::Object(change)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(kind: FieldType) -> FieldDefinition {
        let now = chrono::Utc::now();
        FieldDefinition {
            id: Uuid::nil(),
            object_id: Uuid::nil(),
            api_name: "custom:held".into(),
            label: "Held".into(),
            description: None,
            field_type: kind,
            origin: crate::Origin::Workspace,
            required: false,
            unique: false,
            indexed: false,
            searchable: false,
            track_history: false,
            max_length: None,
            scale: None,
            options: Vec::new(),
            default_value: None,
            reference_object_id: None,
            reference_object: None,
            reference_object_ids: Vec::new(),
            reference_objects: Vec::new(),
            delete_behaviour: None,
            hierarchy: false,
            shown_for: None,
            extensible: false,
            lookup_filter: None,
            formula: None,
            formula_type: None,
            rollup: None,
            read_permission: None,
            write_permission: None,
            governance: Default::default(),
            read_only: false,
            position: 0,
            status: crate::DefinitionStatus::Active,
            version: 1,
            created_at: now,
            created_by: None,
            updated_at: now,
            updated_by: None,
            plugin_settings: None,
        }
    }

    fn photo(n: u128, caption: Option<&str>) -> Value {
        let mut photo = json!({
            "id": Uuid::from_u128(n), "sha256": format!("{n:064x}"), "bytes": 10,
            "width": 4, "height": 3, "type": "image/jpeg", "source": "camera",
            "added_at": "2027-01-01T09:00:00Z",
        });
        if let Some(caption) = caption {
            photo["caption"] = json!(caption);
        }
        photo
    }

    fn code(field: &FieldDefinition, held: &Value, raw: Value) -> &'static str {
        given(field, Some(held), &raw).expect_err("refused").code
    }

    #[test]
    fn a_save_reorders_captions_and_drops_photos() {
        let photos = field(FieldType::Photos);
        let held = json!([photo(1, Some("Before")), photo(2, None), photo(3, None)]);
        let taken = |raw: Value| given(&photos, Some(&held), &raw).expect("taken");
        assert_eq!(taken(held.clone()), Some(held.clone()), "as it was read");
        assert_eq!(
            taken(json!([{"id": Uuid::from_u128(3)}, {"id": Uuid::from_u128(1)}])),
            Some(json!([photo(3, None), photo(1, Some("Before"))])),
            "a caption not sent stays"
        );
        assert_eq!(
            taken(json!([
                {"id": Uuid::from_u128(1), "caption": "  "},
                {"id": Uuid::from_u128(2), "caption": " After "},
                {"id": Uuid::from_u128(3), "caption": null},
            ])),
            Some(json!([
                photo(1, None),
                photo(2, Some("After")),
                photo(3, None)
            ]))
        );
        assert_eq!(taken(json!([])), None);
        assert_eq!(taken(Value::Null), None);
    }

    #[test]
    fn a_save_adds_and_changes_no_photo() {
        let photos = field(FieldType::Photos);
        let held = json!([photo(1, None), photo(2, None)]);
        for raw in [
            json!([photo(9, None)]),
            json!([{"id": "not an id"}]),
            json!([{"id": 7}]),
            json!([{"caption": "none named"}]),
            // Another spelling of an id the field holds.
            json!([{"id": Uuid::from_u128(1).simple().to_string()}]),
            json!([{"id": format!("{{{}}}", Uuid::from_u128(1))}]),
        ] {
            assert_eq!(code(&photos, &held, raw.clone()), FILE_UNKNOWN, "{raw}");
        }
        assert_eq!(
            given(&photos, None, &json!([photo(1, None)]))
                .expect_err("nothing is held")
                .code,
            FILE_UNKNOWN
        );
        let mut other_type = photo(1, None);
        other_type["type"] = json!("text/html");
        let mut other_key = photo(1, None);
        other_key["key"] = json!("00");
        for raw in [
            json!([photo(1, None), photo(1, None)]),
            json!([other_type]),
            json!([other_key]),
            json!([{"id": Uuid::from_u128(1), "caption": {"html": "x"}}]),
            json!(["x"]),
            json!({"id": Uuid::from_u128(1)}),
            json!("text"),
            json!(true),
        ] {
            assert_eq!(code(&photos, &held, raw.clone()), FILE_INVALID, "{raw}");
        }
        for caption in ["a".repeat(256), "a\nb".into()] {
            let raw = json!([{"id": Uuid::from_u128(1), "caption": caption}]);
            assert_eq!(code(&photos, &held, raw), FILE_TEXT_INVALID);
        }
        let longest = json!([{"id": Uuid::from_u128(1), "caption": "é".repeat(255)}]);
        assert!(given(&photos, Some(&held), &longest).is_ok());
    }

    #[test]
    fn a_save_keeps_or_removes_a_signature_and_nothing_else() {
        let signature = field(FieldType::Signature);
        let mut held = photo(1, None);
        held["signer"] = json!("João Ferreira");
        let taken = |raw: Value| given(&signature, Some(&held), &raw).expect("taken");
        assert_eq!(taken(held.clone()), Some(held.clone()));
        assert_eq!(taken(Value::Null), None);
        let mut renamed = held.clone();
        renamed["signer"] = json!("Someone else");
        assert_eq!(code(&signature, &held, renamed), FILE_INVALID);
        assert_eq!(
            code(&signature, &held, json!({"id": Uuid::from_u128(1)})),
            FILE_INVALID
        );
        assert_eq!(code(&signature, &held, photo(2, None)), FILE_UNKNOWN);
        assert_eq!(code(&signature, &held, json!([held])), FILE_INVALID);
    }

    #[test]
    fn history_keeps_the_difference() {
        let named = |n: u128| json!({"id": Uuid::from_u128(n), "sha256": format!("{n:064x}")});
        let id = Uuid::from_u128;
        let list = json!([photo(1, None), photo(2, Some("Old")), photo(3, None)]);
        let after = |value: Value| difference(Some(&list), Some(&value));
        assert_eq!(
            difference(None, Some(&json!([photo(1, Some("x"))]))),
            json!({"added": [named(1)]})
        );
        assert_eq!(
            difference(Some(&json!([photo(1, None)])), None),
            json!({"removed": [named(1)]})
        );
        assert_eq!(
            after(json!([photo(1, None), photo(3, None)])),
            json!({"removed": [named(2)]}),
            "the others are in the order they were"
        );
        assert_eq!(
            after(json!([
                photo(3, None),
                photo(1, None),
                photo(2, Some("New"))
            ])),
            json!({
                "captions": [{"id": id(2), "from": "Old", "to": "New"}],
                "order": [id(3), id(1), id(2)],
            })
        );
    }
}
