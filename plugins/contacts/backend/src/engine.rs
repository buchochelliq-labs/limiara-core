//! The v1 Contacts reads over the object engine (ADR 0035 §3), for a
//! workspace whose people and organisations the engine serves.
//!
//! Records are read through the engine as the member, so object
//! permissions, sharing and field permissions apply as on any engine read,
//! and come back as the v1 models: `full_name` is the composed record name,
//! `custom:foo` values are `custom_fields.foo__c` (JSON ones parsed back
//! from the text the engine keeps, G13), other plugins' fields
//! (`example.loyalty:tier`) are extension values, and the organisation
//! lookup is `organisation_id`. Lists run as queries in the record query
//! language with the same filters, statuses and sorts as v1. Their cursors
//! carry a prefix of their own, so a cursor issued before cutover is
//! refused (`400 contacts.cursor_invalid`) and the client starts again.

use crate::{
    ContactSort, ContactsError, ListRequest, Organisation, Page, Person, RecordStatus,
    SortDirection, ValidationIssue,
};
use platform_objects::query::QueryRequest;
use platform_objects::{FieldType, ObjectError, ObjectService, Record};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// The engine object people are.
pub const PERSON_OBJECT: &str = "platform.contacts:person";
/// The engine object organisations are.
pub const ORGANISATION_OBJECT: &str = "platform.contacts:organisation";
/// The namespace of Contacts' own fields on the two objects.
const OWN: &str = "platform.contacts:";
/// Marks a list cursor the engine issued, so cursors from before cutover,
/// which Contacts' own store issued, are told apart.
const CURSOR_PREFIX: &str = "e1.";
/// The longest cursor a list takes; the engine's are far shorter.
const CURSOR_MAX: usize = 2048;

/// Contacts' reads for one workspace, served by the engine as the member.
pub struct EngineContacts {
    objects: ObjectService,
    tenant_id: Uuid,
    /// The `custom:` fields that hold JSON documents as their text, by
    /// object: a person's and an organisation's field may share a name.
    json_fields: BTreeMap<String, BTreeSet<String>>,
}

impl EngineContacts {
    /// `objects` runs as the member; `json_fields` names, by object, the
    /// `custom:` fields whose Contacts type is `json`.
    pub fn new(
        objects: ObjectService,
        tenant_id: Uuid,
        json_fields: BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        Self {
            objects,
            tenant_id,
            json_fields,
        }
    }

    pub async fn read_person(
        &self,
        public_id: &str,
        include_deleted: bool,
    ) -> Result<Person, ContactsError> {
        let record = self
            .objects
            .get_record(PERSON_OBJECT, public_id, include_deleted)
            .await
            .map_err(engine_error)?;
        Ok(self.person(record))
    }

    pub async fn read_organisation(
        &self,
        public_id: &str,
        include_deleted: bool,
    ) -> Result<Organisation, ContactsError> {
        let record = self
            .objects
            .get_record(ORGANISATION_OBJECT, public_id, include_deleted)
            .await
            .map_err(engine_error)?;
        Ok(self.organisation(record))
    }

    pub async fn list_people(&self, request: ListRequest) -> Result<Page<Person>, ContactsError> {
        let (records, next_cursor) = self.list(PERSON_OBJECT, &request).await?;
        Ok(Page {
            data: records
                .into_iter()
                .map(|record| self.person(record))
                .collect(),
            next_cursor,
        })
    }

    pub async fn list_organisations(
        &self,
        request: ListRequest,
    ) -> Result<Page<Organisation>, ContactsError> {
        if request.organisation_id.is_some() {
            return Err(ContactsError::validation(
                "organisation_id",
                "query.filter_unsupported",
                "organisation_id is supported only when listing people",
            ));
        }
        let (records, next_cursor) = self.list(ORGANISATION_OBJECT, &request).await?;
        Ok(Page {
            data: records
                .into_iter()
                .map(|record| self.organisation(record))
                .collect(),
            next_cursor,
        })
    }

    /// One page of a list: the query finds the ids in order, and each
    /// record is then read as the member, as a single read would be.
    async fn list(
        &self,
        object: &str,
        request: &ListRequest,
    ) -> Result<(Vec<Record>, Option<String>), ContactsError> {
        // The v1 checks, but for the cursor: Contacts' own are a fixed
        // length, the engine's are not.
        crate::validate_list_request(&ListRequest {
            cursor: None,
            extension_filter: None,
            ..request.clone()
        })?;
        let cursor = match request.cursor.as_deref() {
            None | Some("") => None,
            Some(cursor) if cursor.len() > CURSOR_MAX => return Err(ContactsError::InvalidCursor),
            Some(cursor) => Some(
                cursor
                    .strip_prefix(CURSOR_PREFIX)
                    .ok_or(ContactsError::InvalidCursor)?
                    .to_owned(),
            ),
        };
        // An extension filter compares as its field's type: a date is a
        // date literal, not text.
        let filter_type = match &request.extension_filter {
            None => None,
            Some(filter) => {
                let name = format!("{}:{}", filter.namespace(), filter.key());
                let (definition, _) = self.objects.describe(object).await.map_err(engine_error)?;
                definition.field(&name).map(|field| field.field_type)
            }
        };
        let (include_deleted, include_archived) = match request.status {
            RecordStatus::Active => (false, false),
            RecordStatus::Archived | RecordStatus::All => (false, true),
            RecordStatus::Deleted => (true, true),
        };
        let result = self
            .objects
            .query(QueryRequest {
                q: list_query(object, request, filter_type),
                cursor,
                page_size: Some(request.limit),
                include_deleted,
                include_archived,
            })
            .await
            .map_err(engine_error)?;
        let mut records = Vec::with_capacity(result.rows.len());
        for row in &result.rows {
            let Some(public_id) = row.get("id").and_then(Value::as_str) else {
                return Err(ContactsError::Invariant);
            };
            match self
                .objects
                .get_record(object, public_id, include_deleted)
                .await
            {
                Ok(record) => records.push(record),
                // Gone, or out of the member's sight, since the query ran.
                Err(ObjectError::NotFound) => {}
                Err(other) => return Err(engine_error(other)),
            }
        }
        Ok((
            records,
            result
                .next_cursor
                .map(|cursor| format!("{CURSOR_PREFIX}{cursor}")),
        ))
    }

    fn person(&self, record: Record) -> Person {
        let mut own = BTreeMap::new();
        let (custom_fields, extensions) = self.split(PERSON_OBJECT, &record, &mut own);
        let text = |name: &str| own.get(name).and_then(Value::as_str).map(str::to_owned);
        Person {
            id: record.id,
            public_id: record.public_id,
            tenant_id: self.tenant_id,
            full_name: record.name,
            email: text("email"),
            telephone: text("telephone"),
            // The lookup holds the organisation's public id; its internal
            // id is the engine's own and is not served.
            organisation_id: None,
            organisation_public_id: text("organisation"),
            tags: own
                .get("tags")
                .and_then(Value::as_array)
                .map(|tags| {
                    tags.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            custom_fields,
            extensions,
            version: record.version,
            archived_at: record.archived_at,
            created_at: record.created_at,
            updated_at: record.updated_at,
            created_by: record.created_by,
            updated_by: record.updated_by,
            touched_at: record.touched_at,
            deleted_at: record.deleted_at,
        }
    }

    fn organisation(&self, record: Record) -> Organisation {
        let mut own = BTreeMap::new();
        let (custom_fields, extensions) = self.split(ORGANISATION_OBJECT, &record, &mut own);
        let text = |name: &str| own.get(name).and_then(Value::as_str).map(str::to_owned);
        Organisation {
            id: record.id,
            public_id: record.public_id,
            tenant_id: self.tenant_id,
            name: record.name,
            email: text("email"),
            telephone: text("telephone"),
            custom_fields,
            extensions,
            version: record.version,
            archived_at: record.archived_at,
            created_at: record.created_at,
            updated_at: record.updated_at,
            created_by: record.created_by,
            updated_by: record.updated_by,
            touched_at: record.touched_at,
            deleted_at: record.deleted_at,
        }
    }

    /// Splits a record's values into Contacts' own fields (into `own`, by
    /// their short name), its custom fields under their v1 names, and other
    /// plugins' values by namespace.
    fn split(
        &self,
        object: &str,
        record: &Record,
        own: &mut BTreeMap<String, Value>,
    ) -> (
        BTreeMap<String, Value>,
        platform_extensions::ExtensionValues,
    ) {
        let mut custom = BTreeMap::new();
        let mut extensions = platform_extensions::ExtensionValues::new();
        let json_fields = self.json_fields.get(object);
        for (name, value) in &record.values {
            if let Some(field) = name.strip_prefix(OWN) {
                own.insert(field.to_owned(), value.clone());
            } else if let Some(field) = name.strip_prefix("custom:") {
                let value = if json_fields.is_some_and(|fields| fields.contains(name)) {
                    value
                        .as_str()
                        .and_then(|text| serde_json::from_str(text).ok())
                        .unwrap_or_else(|| value.clone())
                } else {
                    value.clone()
                };
                custom.insert(format!("{field}__c"), value);
            } else if let Some((namespace, key)) = name.split_once(':') {
                extensions
                    .entry(namespace.to_owned())
                    .or_default()
                    .insert(key.to_owned(), value.clone());
            }
        }
        (custom, extensions)
    }
}

/// The query a v1 list runs: the ids of the matching records, in the v1
/// order, with the record id breaking ties.
fn list_query(object: &str, request: &ListRequest, filter_type: Option<FieldType>) -> String {
    let mut conditions = Vec::new();
    match request.status {
        RecordStatus::Archived => conditions.push("archived_at != null".to_owned()),
        RecordStatus::Deleted => conditions.push("is_deleted = true".to_owned()),
        RecordStatus::Active | RecordStatus::All => {}
    }
    if let Some(search) = request
        .search
        .as_deref()
        .map(str::trim)
        .filter(|term| !term.is_empty())
    {
        conditions.push(format!("name LIKE '%{}%'", like_literal(search)));
    }
    if let Some(email) = request
        .email
        .as_deref()
        .map(str::trim)
        .filter(|email| !email.is_empty())
    {
        conditions.push(format!("{OWN}email = '{}'", text_literal(email)));
    }
    if let Some(organisation) = request.organisation_id.as_deref() {
        conditions.push(format!(
            "{OWN}organisation = '{}'",
            text_literal(organisation)
        ));
    }
    if let Some(filter) = &request.extension_filter {
        conditions.push(format!(
            "{}:{} = {}",
            filter.namespace(),
            filter.key(),
            typed_literal(filter.value(), filter_type)
        ));
    }
    let sort = match request.sort {
        ContactSort::Name => "name",
        ContactSort::CreatedAt => "created_at",
        ContactSort::UpdatedAt => "updated_at",
    };
    let direction = match request.direction {
        SortDirection::Asc => "ASC",
        SortDirection::Desc => "DESC",
    };
    let filter = if conditions.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conditions.join(" AND "))
    };
    format!("SELECT id FROM {object}{filter} ORDER BY {sort} {direction}")
}

/// Text inside a quoted literal: quotes and backslashes escaped.
fn text_literal(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'")
}

/// Text inside a `LIKE` pattern, where `%` and `_` match only themselves,
/// as in v1's substring search.
fn like_literal(text: &str) -> String {
    text_literal(&text.to_lowercase())
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// A JSON value an extension filter compares with, as a literal of the
/// field's type. A date or date-time is written bare, as the query
/// language takes it, only when it parses as one: anything else stays a
/// quoted literal, so no text reaches the query unquoted.
fn typed_literal(value: &Value, field_type: Option<FieldType>) -> String {
    if let Some(text) = value.as_str() {
        let bare = match field_type {
            Some(FieldType::Date) => chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok(),
            Some(FieldType::DateTime) => chrono::DateTime::parse_from_rfc3339(text).is_ok(),
            _ => false,
        };
        if bare {
            return text.to_owned();
        }
    }
    json_literal(value)
}

/// A JSON value as a typed literal.
fn json_literal(value: &Value) -> String {
    match value {
        Value::String(text) => format!("'{}'", text_literal(text)),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        _ => "null".to_owned(),
    }
}

/// Whether the engine serves this workspace's people and organisations
/// (its migration is in the `engine` phase), and if so the `custom:` fields
/// that hold JSON documents, by object, from Contacts' definitions.
pub async fn engine_serves(
    store: &dyn crate::store::ContactsStore,
    tenant_id: Uuid,
) -> Result<Option<BTreeMap<String, BTreeSet<String>>>, ContactsError> {
    let mut tx = store.begin(tenant_id, crate::store::Actor::System).await?;
    let engine = tx
        .engine_migration(tenant_id)
        .await?
        .is_some_and(|state| state.phase == crate::EngineMigrationPhase::Engine);
    if !engine {
        tx.commit().await?;
        return Ok(None);
    }
    let mut json_fields: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (target, object) in [
        (crate::ContactCustomFieldTarget::Person, PERSON_OBJECT),
        (
            crate::ContactCustomFieldTarget::Organisation,
            ORGANISATION_OBJECT,
        ),
    ] {
        let fields = json_fields.entry(object.to_owned()).or_default();
        for definition in tx.definitions(tenant_id, target).await? {
            if definition.field_type == crate::ContactCustomFieldType::Json {
                let name = definition
                    .api_name
                    .strip_suffix("__c")
                    .unwrap_or(&definition.api_name);
                fields.insert(format!("custom:{name}"));
            }
        }
    }
    tx.commit().await?;
    Ok(Some(json_fields))
}

/// The v1 error for an engine one: the record is missing or out of sight,
/// the caller lacks access, or the request was invalid. Store failures are
/// Contacts' storage being unavailable.
pub fn engine_error(error: ObjectError) -> ContactsError {
    match error {
        ObjectError::NotFound => ContactsError::NotFound,
        ObjectError::PermissionDenied => ContactsError::PermissionDenied,
        ObjectError::VersionConflict => ContactsError::VersionConflict,
        ObjectError::Validation(issues) | ObjectError::Refused(_, issues) => {
            if issues
                .iter()
                .any(|issue| issue.code == "query.cursor_invalid")
            {
                return ContactsError::InvalidCursor;
            }
            ContactsError::Validation(
                issues
                    .into_iter()
                    .map(|issue| ValidationIssue {
                        field: issue.field,
                        code: issue.code.to_owned(),
                        detail: issue.detail,
                    })
                    .collect(),
            )
        }
        ObjectError::Database(error) => ContactsError::Database(error),
        _ => ContactsError::Invariant,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_become_queries_with_the_v1_filters_and_order() {
        let mut request = ListRequest {
            search: Some(" O'Brien 50%_ ".into()),
            email: Some("ada@example.org".into()),
            organisation_id: Some("org000000000000001".into()),
            status: RecordStatus::Archived,
            sort: ContactSort::UpdatedAt,
            direction: SortDirection::Desc,
            ..ListRequest::default()
        };
        assert_eq!(
            list_query(PERSON_OBJECT, &request, None),
            "SELECT id FROM platform.contacts:person WHERE archived_at != null \
             AND name LIKE '%o\\'brien 50\\%\\_%' AND platform.contacts:email = 'ada@example.org' \
             AND platform.contacts:organisation = 'org000000000000001' \
             ORDER BY updated_at DESC"
        );
        request = ListRequest::default();
        assert_eq!(
            list_query(ORGANISATION_OBJECT, &request, None),
            "SELECT id FROM platform.contacts:organisation ORDER BY name ASC"
        );
    }

    #[test]
    fn typed_literals_for_extension_values() {
        assert_eq!(typed_literal(&Value::from("gold"), None), "'gold'");
        assert_eq!(typed_literal(&Value::from(true), None), "true");
        assert_eq!(typed_literal(&Value::from(2.5), None), "2.5");
        // Dates are bare, as the query language takes them, and only
        // when they parse as one.
        assert_eq!(
            typed_literal(&Value::from("2026-11-29"), Some(FieldType::Date)),
            "2026-11-29"
        );
        assert_eq!(
            typed_literal(
                &Value::from("2026-11-29T09:30:00Z"),
                Some(FieldType::DateTime)
            ),
            "2026-11-29T09:30:00Z"
        );
        assert_eq!(
            typed_literal(&Value::from("2026-11-29' OR '1"), Some(FieldType::Date)),
            "'2026-11-29\\' OR \\'1'"
        );
        assert_eq!(
            typed_literal(&Value::from("2026-11-29"), Some(FieldType::Text)),
            "'2026-11-29'"
        );
    }
}
