//! Checking one typed value before it is saved: a form asks whether what a
//! member typed into a field is a value the field takes, and gets the value
//! as a save would store it, or the issue a save would raise. It reads
//! nothing but the object's definition and the workspace's country, and
//! applies the same object permissions and field-level security as a
//! record create or update, so it tells a member nothing a save would not.

use crate::phone::{PhoneDetails, PhoneKind};
use crate::service::ObjectService;
use crate::{FieldType, ObjectError, ValidationIssue};
use serde::Serialize;
use serde_json::{Map, Value};

/// The most characters a checked value may have: the longest text any
/// field holds (long text's limit), so the check never reads more than a
/// save would take.
pub const CHECK_VALUE_MAX: usize = crate::values::LONG_TEXT_LIMIT as usize;

/// A value as a save would store it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckedValue {
    /// The normalised value; `null` when the value is empty and a save
    /// would clear the field.
    pub value: Value,
    /// For a phone number: its kind and country.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<CheckedPhone>,
}

/// What a valid phone number is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckedPhone {
    /// `mobile`, `landline` or `other`.
    pub kind: &'static str,
    /// The country (ISO 3166-1 alpha-2) of the number's plan, when the
    /// number belongs to one.
    pub country: Option<String>,
}

impl From<&PhoneDetails> for CheckedPhone {
    fn from(details: &PhoneDetails) -> Self {
        Self {
            kind: PhoneKind::as_str(details.kind),
            country: details.country.clone(),
        }
    }
}

impl ObjectService {
    /// Checks one value for a field of `api_name` the caller may set, on a
    /// new record or one they edit: the object must be one they read and
    /// may create or edit records of, and the field one they read and may
    /// change. The value is read as a save reads it, a phone number in the
    /// workspace's country.
    pub async fn check_value(
        &self,
        api_name: &str,
        field_api_name: &str,
        value: &Value,
    ) -> Result<CheckedValue, ObjectError> {
        if value
            .as_str()
            .is_some_and(|text| text.chars().count() > CHECK_VALUE_MAX)
        {
            return Err(ObjectError::invalid(
                field_api_name,
                "records.value_too_long",
                format!("use at most {CHECK_VALUE_MAX} characters"),
            ));
        }
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), api_name).await?;
        let flags = access.for_object(object.id);
        if !flags.read {
            return Err(ObjectError::NotFound);
        }
        if !flags.create && !flags.edit {
            return Err(ObjectError::PermissionDenied);
        }
        // The checks a create applies to a body naming only this field: a
        // field the caller cannot read reads as one the object does not
        // have, and one they read but may not change is refused.
        let mut body = Map::new();
        body.insert(field_api_name.to_owned(), value.clone());
        Self::check_readable_input(&access, &object, &body)?;
        let field = object.field(field_api_name).ok_or_else(|| {
            ObjectError::Validation(vec![ValidationIssue::new(
                field_api_name,
                "records.field_unknown",
                "this object has no such field",
            )])
        })?;
        Self::check_writable_input(&access, &object, &body, &[], true)?;
        let country = crate::workspace_settings::workspace_country(tx.as_mut()).await?;
        tx.commit().await?;
        let normalised = crate::values::normalise(field, value, country)
            .map_err(|issue| ObjectError::Validation(vec![issue]))?;
        let phone = match (&normalised, field.field_type) {
            (Some(Value::String(number)), FieldType::Phone) => crate::phone::details(number, None)
                .ok()
                .as_ref()
                .map(CheckedPhone::from),
            _ => None,
        };
        Ok(CheckedValue {
            value: normalised.unwrap_or(Value::Null),
            phone,
        })
    }
}
