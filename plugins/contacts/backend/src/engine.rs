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
use platform_objects::{FieldType, MutationContext, ObjectError, ObjectService, Record};
use serde_json::{Map, Value};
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
    /// Contacts' custom field definitions, by object.
    definitions: Definitions,
    /// Where the request's writes come from, as the host verified it.
    source: Option<platform_objects::MutationSource>,
}

/// Contacts' custom field definitions for a workspace the engine serves, by
/// engine object: a person's and an organisation's field may share a name.
#[derive(Debug, Clone, Default)]
pub struct Definitions {
    by_object: BTreeMap<String, Vec<crate::ContactCustomFieldDefinition>>,
}

impl Definitions {
    /// The definitions of one engine object.
    pub fn of(&self, object: &str) -> &[crate::ContactCustomFieldDefinition] {
        self.by_object.get(object).map_or(&[][..], Vec::as_slice)
    }

    /// The `custom:` fields of one object that hold JSON documents as
    /// their text.
    pub fn json_fields(&self, object: &str) -> BTreeSet<String> {
        self.of(object)
            .iter()
            .filter(|definition| definition.field_type == crate::ContactCustomFieldType::Json)
            .map(|definition| engine_field(&definition.api_name))
            .collect()
    }
}

/// The engine field a Contacts custom field is: `badge__c` is
/// `custom:badge`.
pub fn engine_field(api_name: &str) -> String {
    format!(
        "custom:{}",
        api_name.strip_suffix("__c").unwrap_or(api_name)
    )
}

impl EngineContacts {
    /// `objects` runs as the member; `definitions` are Contacts' custom
    /// field definitions, from [`engine_serves`].
    pub fn new(objects: ObjectService, tenant_id: Uuid, definitions: Definitions) -> Self {
        Self {
            objects,
            tenant_id,
            definitions,
            source: None,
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

    /// A person's v1 activity timeline: the engine's activity for the
    /// record (ADR 0017, "Record activity"), newest first, at most v1's
    /// page. As in v1, a person in the recycle bin has none to show.
    pub async fn person_activity(
        &self,
        public_id: &str,
    ) -> Result<Vec<crate::ActivityEntry>, ContactsError> {
        self.read_person(public_id, false).await?;
        self.activity(PERSON_OBJECT, public_id).await
    }

    /// An organisation's v1 activity timeline, as for people.
    pub async fn organisation_activity(
        &self,
        public_id: &str,
    ) -> Result<Vec<crate::ActivityEntry>, ContactsError> {
        self.read_organisation(public_id, false).await?;
        self.activity(ORGANISATION_OBJECT, public_id).await
    }

    /// The record's activity as v1 entries: each write's id (a migrated
    /// entry keeps its Contacts event id), what it did, the version it left
    /// the record at, who made it and when. Read as the member, so a record
    /// they cannot see has none.
    async fn activity(
        &self,
        object: &str,
        public_id: &str,
    ) -> Result<Vec<crate::ActivityEntry>, ContactsError> {
        let limit =
            u16::try_from(crate::ACTIVITY_PAGE_LIMIT).map_err(|_| ContactsError::Invariant)?;
        let page = self
            .objects
            .record_activity(object, public_id, None, Some(limit))
            .await
            .map_err(engine_error)?;
        Ok(page
            .entries
            .into_iter()
            .map(|entry| crate::ActivityEntry {
                event_id: entry.id,
                action: entry.kind.as_str().to_owned(),
                entity_version: entry.version,
                actor_id: entry.changed_by,
                occurred_at: entry.changed_at,
            })
            .collect())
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
        person_from_record(&self.definitions, self.tenant_id, record)
    }

    fn organisation(&self, record: Record) -> Organisation {
        organisation_from_record(&self.definitions, self.tenant_id, record)
    }
}

/// A person record as v1 reads it, with `definitions`' custom fields.
pub fn person_from_record(definitions: &Definitions, tenant_id: Uuid, record: Record) -> Person {
    let mut own = BTreeMap::new();
    let (custom_fields, extensions) = split(definitions, PERSON_OBJECT, &record, &mut own);
    let text = |name: &str| own.get(name).and_then(Value::as_str).map(str::to_owned);
    Person {
        id: record.id,
        public_id: record.public_id,
        tenant_id,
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

/// An organisation record as v1 reads it, with `definitions`' custom fields.
pub fn organisation_from_record(
    definitions: &Definitions,
    tenant_id: Uuid,
    record: Record,
) -> Organisation {
    let mut own = BTreeMap::new();
    let (custom_fields, extensions) = split(definitions, ORGANISATION_OBJECT, &record, &mut own);
    let text = |name: &str| own.get(name).and_then(Value::as_str).map(str::to_owned);
    Organisation {
        id: record.id,
        public_id: record.public_id,
        tenant_id,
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
    definitions: &Definitions,
    object: &str,
    record: &Record,
    own: &mut BTreeMap<String, Value>,
) -> (
    BTreeMap<String, Value>,
    platform_extensions::ExtensionValues,
) {
    let mut custom = BTreeMap::new();
    let mut extensions = platform_extensions::ExtensionValues::new();
    let json_fields = definitions.json_fields(object);
    for (name, value) in &record.values {
        if let Some(field) = name.strip_prefix(OWN) {
            own.insert(field.to_owned(), value.clone());
        } else if let Some(field) = name.strip_prefix("custom:") {
            let value = if json_fields.contains(name) {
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

/// Splits a `full_name` into first and last name by ADR 0035 §1: white
/// space trimmed and collapsed; one word is the last name; otherwise the
/// last word is the last name and the words before it the first name.
pub fn split_name(full_name: &str) -> (Option<String>, String) {
    let words: Vec<&str> = full_name.split_whitespace().collect();
    match words.split_last() {
        None => (None, String::new()),
        Some((last, [])) => (None, (*last).to_owned()),
        Some((last, first)) => (Some(first.join(" ")), (*last).to_owned()),
    }
}

/// The v1 writes over the engine (ADR 0035 §3). Each validates as v1 does
/// first, so v1 clients keep v1's codes for what they send, then writes
/// through the engine as the member, where object permissions, sharing,
/// field permissions, validation rules and automations apply. A `PUT` is a
/// whole record: fields it leaves out are cleared, but for custom fields
/// whose definition is disabled or archived, which keep their values as in
/// v1. Archived records refuse edits (`409 contacts.version_conflict`), as
/// v1 did.
impl EngineContacts {
    /// Records writes as coming from `source`, as the host verified it.
    pub fn with_source(mut self, source: platform_objects::MutationSource) -> Self {
        self.source = Some(source);
        self
    }

    fn mutation(&self, context: &crate::ContactsMutationContext) -> MutationContext {
        let mut mutation = MutationContext::new(context.correlation_id());
        mutation.causation_id = context.causation_id();
        match self.source {
            Some(source) => mutation.with_source(source),
            None => mutation,
        }
    }

    pub async fn create_person(
        &self,
        input: crate::CreatePerson,
        extensions: Option<&platform_extensions::ValidatedExtensionPatch>,
        context: crate::ContactsMutationContext,
    ) -> Result<Person, ContactsError> {
        crate::validate_person(&input)?;
        let custom = crate::validate_custom_fields(
            &input.custom_fields,
            self.definitions.of(PERSON_OBJECT),
            None,
        )?;
        self.require_organisation(input.organisation_id.as_deref())
            .await?;
        let mut body = person_body(
            &input.full_name,
            input.email.as_deref(),
            input.telephone.as_deref(),
            input.organisation_id.as_deref(),
            &input.tags,
            false,
        );
        self.custom_body(PERSON_OBJECT, &custom, None, &mut body);
        if let Some(patch) = extensions {
            require_target(patch, crate::PERSON_RESOURCE)?;
            extension_body(patch, &Default::default(), &mut body)?;
        }
        let record = self
            .objects
            .create_record(PERSON_OBJECT, &body, self.mutation(&context))
            .await
            .map_err(|error| v1_error(PERSON_OBJECT, error))?;
        Ok(self.person(record))
    }

    pub async fn update_person(
        &self,
        public_id: &str,
        input: crate::UpdatePerson,
        extensions: Option<&platform_extensions::ValidatedExtensionPatch>,
        context: crate::ContactsMutationContext,
    ) -> Result<Person, ContactsError> {
        crate::validation::validate_person_update(&input)?;
        let current = self
            .editable(PERSON_OBJECT, public_id, input.expected_version)
            .await?;
        let held = self.person(current.clone());
        let custom = crate::validate_custom_fields(
            &input.custom_fields,
            self.definitions.of(PERSON_OBJECT),
            Some(&held.custom_fields),
        )?;
        self.require_organisation(input.organisation_id.as_deref())
            .await?;
        let mut body = person_body(
            &input.full_name,
            input.email.as_deref(),
            input.telephone.as_deref(),
            input.organisation_id.as_deref(),
            &input.tags,
            true,
        );
        self.custom_body(PERSON_OBJECT, &custom, Some(&current), &mut body);
        if let Some(patch) = extensions {
            require_target(patch, crate::PERSON_RESOURCE)?;
            extension_body(patch, &held.extensions, &mut body)?;
        }
        let record = self
            .objects
            .update_record(
                PERSON_OBJECT,
                public_id,
                input.expected_version,
                &body,
                self.mutation(&context),
            )
            .await
            .map_err(|error| v1_error(PERSON_OBJECT, error))?;
        Ok(self.person(record))
    }

    /// Writes only extension values, as `PATCH .../extensions` does.
    pub async fn update_person_extensions(
        &self,
        public_id: &str,
        expected_version: i64,
        patch: &platform_extensions::ValidatedExtensionPatch,
        context: crate::ContactsMutationContext,
    ) -> Result<Person, ContactsError> {
        crate::validation::validate_expected_version(expected_version)?;
        require_target(patch, crate::PERSON_RESOURCE)?;
        let current = self
            .editable(PERSON_OBJECT, public_id, expected_version)
            .await?;
        let held = self.person(current);
        let mut body = Map::new();
        extension_body(patch, &held.extensions, &mut body)?;
        let record = self
            .objects
            .update_record(
                PERSON_OBJECT,
                public_id,
                expected_version,
                &body,
                self.mutation(&context),
            )
            .await
            .map_err(|error| v1_error(PERSON_OBJECT, error))?;
        Ok(self.person(record))
    }

    pub async fn create_organisation(
        &self,
        input: crate::CreateOrganisation,
        context: crate::ContactsMutationContext,
    ) -> Result<Organisation, ContactsError> {
        crate::validate_organisation(&input)?;
        let custom = crate::validate_custom_fields(
            &input.custom_fields,
            self.definitions.of(ORGANISATION_OBJECT),
            None,
        )?;
        let mut body = organisation_body(
            &input.name,
            input.email.as_deref(),
            input.telephone.as_deref(),
            false,
        );
        self.custom_body(ORGANISATION_OBJECT, &custom, None, &mut body);
        let record = self
            .objects
            .create_record(ORGANISATION_OBJECT, &body, self.mutation(&context))
            .await
            .map_err(|error| v1_error(ORGANISATION_OBJECT, error))?;
        Ok(self.organisation(record))
    }

    pub async fn update_organisation(
        &self,
        public_id: &str,
        input: crate::UpdateOrganisation,
        context: crate::ContactsMutationContext,
    ) -> Result<Organisation, ContactsError> {
        crate::validation::validate_organisation_update(&input)?;
        let current = self
            .editable(ORGANISATION_OBJECT, public_id, input.expected_version)
            .await?;
        let held = self.organisation(current.clone());
        let custom = crate::validate_custom_fields(
            &input.custom_fields,
            self.definitions.of(ORGANISATION_OBJECT),
            Some(&held.custom_fields),
        )?;
        let mut body = organisation_body(
            &input.name,
            input.email.as_deref(),
            input.telephone.as_deref(),
            true,
        );
        self.custom_body(ORGANISATION_OBJECT, &custom, Some(&current), &mut body);
        let record = self
            .objects
            .update_record(
                ORGANISATION_OBJECT,
                public_id,
                input.expected_version,
                &body,
                self.mutation(&context),
            )
            .await
            .map_err(|error| v1_error(ORGANISATION_OBJECT, error))?;
        Ok(self.organisation(record))
    }

    /// Writes only extension values on an organisation.
    pub async fn update_organisation_extensions(
        &self,
        public_id: &str,
        expected_version: i64,
        patch: &platform_extensions::ValidatedExtensionPatch,
        context: crate::ContactsMutationContext,
    ) -> Result<Organisation, ContactsError> {
        crate::validation::validate_expected_version(expected_version)?;
        require_target(patch, crate::ORGANISATION_RESOURCE)?;
        let current = self
            .editable(ORGANISATION_OBJECT, public_id, expected_version)
            .await?;
        let held = self.organisation(current);
        let mut body = Map::new();
        extension_body(patch, &held.extensions, &mut body)?;
        let record = self
            .objects
            .update_record(
                ORGANISATION_OBJECT,
                public_id,
                expected_version,
                &body,
                self.mutation(&context),
            )
            .await
            .map_err(|error| v1_error(ORGANISATION_OBJECT, error))?;
        Ok(self.organisation(record))
    }

    /// Archives a person (`archive` is one-way in v1).
    pub async fn archive_person(
        &self,
        public_id: &str,
        expected_version: i64,
        context: crate::ContactsMutationContext,
    ) -> Result<Person, ContactsError> {
        let record = self
            .lifecycle(
                PERSON_OBJECT,
                public_id,
                expected_version,
                Lifecycle::Archive,
                &context,
            )
            .await?;
        Ok(self.person(record))
    }

    pub async fn archive_organisation(
        &self,
        public_id: &str,
        expected_version: i64,
        context: crate::ContactsMutationContext,
    ) -> Result<Organisation, ContactsError> {
        let record = self
            .lifecycle(
                ORGANISATION_OBJECT,
                public_id,
                expected_version,
                Lifecycle::Archive,
                &context,
            )
            .await?;
        Ok(self.organisation(record))
    }

    /// Moves a person to the recycle bin, or (`deleted` false) back.
    pub async fn set_person_deleted(
        &self,
        public_id: &str,
        expected_version: i64,
        deleted: bool,
        context: crate::ContactsMutationContext,
    ) -> Result<Person, ContactsError> {
        let step = if deleted {
            Lifecycle::Delete
        } else {
            Lifecycle::Undelete
        };
        let record = self
            .lifecycle(PERSON_OBJECT, public_id, expected_version, step, &context)
            .await?;
        Ok(self.person(record))
    }

    pub async fn set_organisation_deleted(
        &self,
        public_id: &str,
        expected_version: i64,
        deleted: bool,
        context: crate::ContactsMutationContext,
    ) -> Result<Organisation, ContactsError> {
        let step = if deleted {
            Lifecycle::Delete
        } else {
            Lifecycle::Undelete
        };
        let record = self
            .lifecycle(
                ORGANISATION_OBJECT,
                public_id,
                expected_version,
                step,
                &context,
            )
            .await?;
        Ok(self.organisation(record))
    }

    async fn lifecycle(
        &self,
        object: &str,
        public_id: &str,
        expected_version: i64,
        step: Lifecycle,
        context: &crate::ContactsMutationContext,
    ) -> Result<Record, ContactsError> {
        crate::validation::validate_expected_version(expected_version)?;
        let mutation = self.mutation(context);
        let outcome = match step {
            Lifecycle::Archive => {
                // v1 archives only live, unarchived records.
                self.editable(object, public_id, expected_version).await?;
                self.objects
                    .archive_record(object, public_id, expected_version, mutation)
                    .await
            }
            Lifecycle::Delete => {
                self.objects
                    .delete_record(object, public_id, expected_version, mutation)
                    .await
            }
            Lifecycle::Undelete => {
                self.objects
                    .undelete_record(object, public_id, expected_version, mutation)
                    .await
            }
        };
        outcome.map_err(|error| v1_error(object, error))
    }

    /// The record a v1 edit may change: live, not archived, at the version
    /// the client read.
    async fn editable(
        &self,
        object: &str,
        public_id: &str,
        expected_version: i64,
    ) -> Result<Record, ContactsError> {
        let record = self
            .objects
            .get_record(object, public_id, false)
            .await
            .map_err(engine_error)?;
        if record.archived_at.is_some() || record.version != expected_version {
            return Err(ContactsError::VersionConflict);
        }
        Ok(record)
    }

    /// The organisation a person points at must be one the member can see,
    /// as v1 resolved it.
    async fn require_organisation(&self, public_id: Option<&str>) -> Result<(), ContactsError> {
        let Some(public_id) = public_id else {
            return Ok(());
        };
        if !platform_id::PublicId::parse(public_id).is_ok_and(|id| id.prefix() == "org") {
            return Err(ContactsError::validation(
                "organisation_id",
                "public_id.invalid",
                "organisation_id must be a valid org public identifier",
            ));
        }
        self.objects
            .get_record(ORGANISATION_OBJECT, public_id, false)
            .await
            .map(|_| ())
            .map_err(engine_error)
    }

    /// Custom field values under their engine names: JSON ones as their
    /// text. A whole-record update clears an active field it leaves out;
    /// disabled and archived ones keep their values, as in v1.
    fn custom_body(
        &self,
        object: &str,
        values: &BTreeMap<String, Value>,
        current: Option<&Record>,
        body: &mut Map<String, Value>,
    ) {
        for definition in self.definitions.of(object) {
            let field = engine_field(&definition.api_name);
            if !definition.is_active() {
                continue;
            }
            match values.get(&definition.api_name) {
                Some(value) if definition.field_type == crate::ContactCustomFieldType::Json => {
                    body.insert(field, Value::String(value.to_string()));
                }
                Some(value) => {
                    body.insert(field, value.clone());
                }
                None if current.is_some_and(|record| record.values.contains_key(&field)) => {
                    body.insert(field, Value::Null);
                }
                None => {}
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Lifecycle {
    Archive,
    Delete,
    Undelete,
}

/// A person's standard fields for the engine: the name split into its
/// parts by §1's rule. An update sets every one, clearing what it leaves
/// out; a create leaves blanks out.
fn person_body(
    full_name: &str,
    email: Option<&str>,
    telephone: Option<&str>,
    organisation: Option<&str>,
    tags: &[String],
    update: bool,
) -> Map<String, Value> {
    let (first, last) = split_name(full_name);
    let mut body = Map::new();
    let mut set = |field: &str, value: Option<Value>| match value {
        Some(value) => {
            body.insert(format!("{OWN}{field}"), value);
        }
        None if update => {
            body.insert(format!("{OWN}{field}"), Value::Null);
        }
        None => {}
    };
    set("first_name", first.map(Value::String));
    set("last_name", Some(Value::String(last)));
    set("email", email.map(|text| Value::String(text.to_owned())));
    set(
        "telephone",
        telephone.map(|text| Value::String(text.to_owned())),
    );
    set(
        "organisation",
        organisation.map(|text| Value::String(text.to_owned())),
    );
    set(
        "tags",
        (!tags.is_empty()).then(|| Value::Array(tags.iter().cloned().map(Value::String).collect())),
    );
    body
}

/// An organisation's standard fields for the engine.
fn organisation_body(
    name: &str,
    email: Option<&str>,
    telephone: Option<&str>,
    update: bool,
) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("name".into(), Value::String(name.to_owned()));
    for (field, value) in [("email", email), ("telephone", telephone)] {
        match value {
            Some(text) => {
                body.insert(format!("{OWN}{field}"), Value::String(text.to_owned()));
            }
            None if update => {
                body.insert(format!("{OWN}{field}"), Value::Null);
            }
            None => {}
        }
    }
    body
}

/// Other plugins' values a validated patch leaves, under their engine
/// names (`example.loyalty:tier`); a value it removes is cleared.
fn extension_body(
    patch: &platform_extensions::ValidatedExtensionPatch,
    current: &platform_extensions::ExtensionValues,
    body: &mut Map<String, Value>,
) -> Result<(), ContactsError> {
    let mut after = current.clone();
    // Refused as v1 refuses it: values over the stored limit are a
    // validation error, not a failure.
    patch
        .apply(&mut after)
        .map_err(crate::service::map_extension_error)?;
    let names = |values: &platform_extensions::ExtensionValues| -> BTreeMap<String, Value> {
        values
            .iter()
            .flat_map(|(namespace, fields)| {
                fields
                    .iter()
                    .map(move |(key, value)| (format!("{namespace}:{key}"), value.clone()))
            })
            .collect()
    };
    let (before, after) = (names(current), names(&after));
    for (name, value) in &after {
        if before.get(name) != Some(value) {
            body.insert(name.clone(), value.clone());
        }
    }
    for name in before.keys().filter(|name| !after.contains_key(*name)) {
        body.insert(name.clone(), Value::Null);
    }
    Ok(())
}

fn require_target(
    patch: &platform_extensions::ValidatedExtensionPatch,
    target: &str,
) -> Result<(), ContactsError> {
    if patch.target() == target {
        Ok(())
    } else {
        Err(ContactsError::Invariant)
    }
}

/// The v1 field an engine field is: `platform.contacts:email` is `email`,
/// either name part is `full_name`, `custom:foo` is `custom_fields.foo__c`,
/// and another plugin's field is `extensions.<namespace>.<key>`.
fn v1_field(object: &str, field: &str) -> String {
    let field = field.rsplit('/').next().unwrap_or(field);
    if let Some(own) = field.strip_prefix(OWN) {
        return match own {
            "first_name" | "last_name" => "full_name".to_owned(),
            other => other.to_owned(),
        };
    }
    if let Some(custom) = field.strip_prefix("custom:") {
        return format!("custom_fields.{custom}__c");
    }
    if field == "name" && object == PERSON_OBJECT {
        return "full_name".to_owned();
    }
    match field.split_once(':') {
        Some((namespace, key)) => format!("extensions.{namespace}.{key}"),
        None => field.to_owned(),
    }
}

/// An engine refusal of a v1 write, under v1's field names; a duplicate
/// unique value is v1's `custom_field.not_unique`.
fn v1_error(object: &str, error: ObjectError) -> ContactsError {
    match error {
        ObjectError::Validation(issues) | ObjectError::Refused(_, issues) => {
            ContactsError::Validation(
                issues
                    .into_iter()
                    .map(|issue| ValidationIssue {
                        field: v1_field(object, &issue.field),
                        code: issue.code.to_owned(),
                        detail: issue.detail,
                    })
                    .collect(),
            )
        }
        ObjectError::Conflict("records.duplicate_value") => ContactsError::validation(
            "custom_fields",
            "custom_field.not_unique",
            "a unique custom field already has this value",
        ),
        other => engine_error(other),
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

impl EngineContacts {
    /// Whether the member may read `object`'s custom field definitions on
    /// the engine: with `objects.manage`, or with both a role's `customise`
    /// grant on it (G10, which is what `contacts.settings.manage` becomes
    /// after cutover) and read access to its records (decided 2026-12-02:
    /// customising alone does not show them).
    async fn customises(&self, object: &str) -> Result<bool, ContactsError> {
        if self.objects.caller().can_manage() {
            return Ok(true);
        }
        match self.objects.describe(object).await {
            Ok((_, flags)) => Ok(flags.customise && flags.read),
            Err(ObjectError::NotFound) => Ok(false),
            Err(other) => Err(engine_error(other)),
        }
    }

    /// The v1 definitions of one object's custom fields, by API name, for a
    /// member who may customise it.
    pub async fn list_definitions(
        &self,
        target: crate::ContactCustomFieldTarget,
    ) -> Result<Vec<crate::ContactCustomFieldDefinition>, ContactsError> {
        let object = object_of(target);
        if !self.customises(object).await? {
            return Err(ContactsError::PermissionDenied);
        }
        let mut definitions = self.definitions.of(object).to_vec();
        definitions.sort_by(|a, b| a.api_name.cmp(&b.api_name));
        Ok(definitions)
    }

    /// One v1 definition, by its id (its engine field's), on an object the
    /// member may customise. One on an object they may not is not found.
    pub async fn get_definition(
        &self,
        id: Uuid,
    ) -> Result<crate::ContactCustomFieldDefinition, ContactsError> {
        let mut customises_any = false;
        for object in [PERSON_OBJECT, ORGANISATION_OBJECT] {
            if !self.customises(object).await? {
                continue;
            }
            customises_any = true;
            if let Some(found) = self
                .definitions
                .of(object)
                .iter()
                .find(|definition| definition.id == id)
            {
                return Ok(found.clone());
            }
        }
        Err(if customises_any {
            ContactsError::NotFound
        } else {
            ContactsError::PermissionDenied
        })
    }
}

/// The rules a v1 definition's limits may become, by suffix
/// ([`crate::field_plan::plan`]); a change removes those it no longer has.
const RULE_SUFFIXES: [&str; 4] = ["min_length", "max_length", "minimum", "maximum"];

impl EngineContacts {
    /// Creates a v1 custom field on the engine: its field and the rules
    /// guarding it, together, as the member and under the engine's rules
    /// (ADR 0039 §11: `customise` on the object with read access to its
    /// records, or the schema duty). The field has no read permission, as
    /// any field a customiser adds; administrators restrict or classify it.
    pub async fn create_definition(
        &self,
        input: crate::CreateCustomFieldDefinition,
        context: crate::ContactsMutationContext,
    ) -> Result<crate::ContactCustomFieldDefinition, ContactsError> {
        crate::validate_custom_field_definition(&input)?;
        let object = object_of(input.applies_to);
        if !self.customises(object).await? {
            return Err(ContactsError::PermissionDenied);
        }
        let now = chrono::Utc::now();
        let draft = crate::ContactCustomFieldDefinition {
            id: Uuid::nil(),
            tenant_id: self.tenant_id,
            applies_to: input.applies_to,
            api_name: input.api_name,
            label: input.label,
            description: input.description,
            field_type: input.field_type,
            required: input.required,
            unique_per_tenant: input.unique_per_tenant,
            indexed: input.indexed,
            options: input.options,
            validation_schema: input.validation_schema,
            data_classification: input.data_classification,
            purpose: input.purpose,
            retention_days: input.retention_days,
            encrypted: input.encrypted,
            version: 0,
            disabled_at: None,
            archived_at: None,
            created_at: now,
            updated_at: now,
        };
        // A new field holds no values yet: numbers keep as many places as
        // the engine allows, text without a declared limit is engine text.
        let planned = crate::field_plan::plan(
            object,
            &draft,
            crate::field_plan::ValueStats {
                max_chars: 0,
                max_decimals: crate::field_plan::SCALE_LIMIT,
            },
        );
        let field = self
            .objects
            .create_field_guarded(
                object,
                planned.input,
                planned.rules,
                self.mutation(&context),
            )
            .await
            .map_err(definition_error)?;
        definition_from_field(self.tenant_id, input.applies_to, &field)
            .ok_or(ContactsError::Invariant)
    }

    /// Changes a v1 custom field on the engine: its field and the rules
    /// guarding it, together. The field's type, scale and uniqueness stay
    /// as they are: the engine does not change them on a member's edit.
    pub async fn update_definition(
        &self,
        id: Uuid,
        input: crate::UpdateCustomFieldDefinition,
        context: crate::ContactsMutationContext,
    ) -> Result<crate::ContactCustomFieldDefinition, ContactsError> {
        let (existing, field) = self.definition_field(id).await?;
        crate::validation::validate_custom_field_definition_update(&existing, &input)?;
        if existing.archived_at.is_some() || input.expected_version != field.version {
            return Err(ContactsError::VersionConflict);
        }
        if input.unique_per_tenant != existing.unique_per_tenant {
            return Err(ContactsError::validation(
                "unique_per_tenant",
                "custom_field.unique_unchangeable",
                "uniqueness cannot change once the field exists",
            ));
        }
        let object = object_of(existing.applies_to);
        let desired = crate::ContactCustomFieldDefinition {
            label: input.label,
            description: input.description,
            required: input.required,
            indexed: input.indexed,
            options: input.options,
            validation_schema: input.validation_schema,
            data_classification: input.data_classification,
            purpose: input.purpose,
            retention_days: input.retention_days,
            encrypted: input.encrypted,
            ..existing.clone()
        };
        // Planned as the field already is, so the plan keeps its type.
        let stats = crate::field_plan::ValueStats {
            max_chars: if field.field_type == FieldType::LongText {
                crate::field_plan::TEXT_LIMIT + 1
            } else {
                0
            },
            max_decimals: field
                .scale
                .and_then(|scale| u32::try_from(scale).ok())
                .unwrap_or(0),
        };
        let planned = crate::field_plan::plan(object, &desired, stats);
        if planned.input.field_type != field.field_type {
            return Err(ContactsError::validation(
                "validation_schema",
                "custom_field.max_length_invalid",
                format!(
                    "this field keeps at most {} characters",
                    crate::field_plan::TEXT_LIMIT
                ),
            ));
        }
        let wanted = &planned.input;
        let mut change = update(field.version);
        change.label = (field.label != wanted.label).then(|| wanted.label.clone());
        change.description =
            (field.description != wanted.description).then(|| wanted.description.clone());
        change.required = (field.required != wanted.required).then_some(wanted.required);
        let indexed = wanted.indexed || wanted.unique;
        change.indexed = (field.indexed != indexed).then_some(indexed);
        // The engine keeps a limit until it is replaced, so a limit taken
        // away becomes the type's own.
        let max_length = wanted.max_length.or_else(|| {
            field
                .max_length
                .and_then(|_| type_length_limit(field.field_type))
        });
        change.max_length = max_length.filter(|max| field.max_length != Some(*max));
        let option_values = |options: &[platform_objects::PicklistOption]| -> Vec<String> {
            options.iter().map(|option| option.value.clone()).collect()
        };
        change.options = (matches!(
            field.field_type,
            FieldType::Picklist | FieldType::MultiPicklist
        ) && option_values(&field.options) != option_values(&wanted.options))
        .then(|| wanted.options.clone());
        change.governance =
            (field.governance != wanted.governance).then(|| wanted.governance.clone());
        let settings = V1FieldSettings::of(&desired).carrying(&field).document();
        change.plugin_settings = (field.plugin_settings != settings).then_some(settings);
        let name = field
            .api_name
            .strip_prefix("custom:")
            .ok_or(ContactsError::Invariant)?;
        let rules = platform_objects::FieldRules {
            remove: RULE_SUFFIXES
                .iter()
                .map(|suffix| format!("{name}_{suffix}"))
                .filter(|rule| !planned.rules.iter().any(|kept| &kept.name == rule))
                .collect(),
            set: planned.rules,
        };
        let changed = self
            .objects
            .update_field_guarded(
                object,
                &field.api_name,
                change,
                rules,
                self.mutation(&context),
            )
            .await
            .map_err(definition_error)?;
        definition_from_field(self.tenant_id, existing.applies_to, &changed)
            .ok_or(ContactsError::Invariant)
    }

    /// Disables a v1 custom field: its field becomes read-only, keeping
    /// its values, and its rules go.
    pub async fn disable_definition(
        &self,
        id: Uuid,
        expected_version: i64,
        context: crate::ContactsMutationContext,
    ) -> Result<crate::ContactCustomFieldDefinition, ContactsError> {
        self.retire_definition(id, expected_version, false, context)
            .await
    }

    /// Archives a v1 custom field, disabled or not: as disabling, and it
    /// can no longer be changed through v1.
    pub async fn archive_definition(
        &self,
        id: Uuid,
        expected_version: i64,
        context: crate::ContactsMutationContext,
    ) -> Result<crate::ContactCustomFieldDefinition, ContactsError> {
        self.retire_definition(id, expected_version, true, context)
            .await
    }

    async fn retire_definition(
        &self,
        id: Uuid,
        expected_version: i64,
        archive: bool,
        context: crate::ContactsMutationContext,
    ) -> Result<crate::ContactCustomFieldDefinition, ContactsError> {
        crate::validation::validate_expected_version(expected_version)?;
        let (existing, field) = self.definition_field(id).await?;
        if existing.archived_at.is_some() || expected_version != field.version {
            return Err(ContactsError::VersionConflict);
        }
        let now = chrono::Utc::now();
        let mut settings = V1FieldSettings::of(&existing).carrying(&field);
        settings.disabled_at = Some(existing.disabled_at.unwrap_or(now));
        // The version this change gives the field, which the event
        // translator reads to publish a disable or archive event for it.
        let next = field.version + 1;
        if archive {
            settings.archived_at = Some(now);
            settings.archived_version = Some(next);
        } else {
            settings.disabled_versions.push(next);
            let excess = settings
                .disabled_versions
                .len()
                .saturating_sub(LIFECYCLE_VERSIONS_KEPT);
            settings.disabled_versions.drain(..excess);
        }
        let mut change = update(field.version);
        change.read_only = (!field.read_only).then_some(true);
        change.required = field.required.then_some(false);
        change.plugin_settings = Some(settings.document());
        let name = field
            .api_name
            .strip_prefix("custom:")
            .ok_or(ContactsError::Invariant)?;
        let rules = platform_objects::FieldRules {
            set: Vec::new(),
            remove: RULE_SUFFIXES
                .iter()
                .map(|suffix| format!("{name}_{suffix}"))
                .collect(),
        };
        let object = object_of(existing.applies_to);
        let changed = self
            .objects
            .update_field_guarded(
                object,
                &field.api_name,
                change,
                rules,
                self.mutation(&context),
            )
            .await
            .map_err(definition_error)?;
        definition_from_field(self.tenant_id, existing.applies_to, &changed)
            .ok_or(ContactsError::Invariant)
    }

    /// A v1 definition the member may customise, with its engine field as
    /// it is now.
    async fn definition_field(
        &self,
        id: Uuid,
    ) -> Result<
        (
            crate::ContactCustomFieldDefinition,
            platform_objects::FieldDefinition,
        ),
        ContactsError,
    > {
        let definition = self.get_definition(id).await?;
        let (object, _) = self
            .objects
            .describe(object_of(definition.applies_to))
            .await
            .map_err(engine_error)?;
        let field = object
            .fields
            .into_iter()
            .find(|field| field.id == id)
            .ok_or(ContactsError::NotFound)?;
        Ok((definition, field))
    }
}

/// A field change that changes nothing yet.
fn update(expected_version: i64) -> platform_objects::UpdateField {
    platform_objects::UpdateField {
        expected_version,
        label: None,
        description: None,
        required: None,
        indexed: None,
        searchable: None,
        track_history: None,
        max_length: None,
        options: None,
        default_value: None,
        position: None,
        formula: None,
        lookup_filter: None,
        shown_for: None,
        reference_objects: None,
        read_permission: None,
        write_permission: None,
        governance: None,
        read_only: None,
        plugin_settings: None,
    }
}

/// The v1 error for an engine one on a definition write: a name already
/// taken is v1's conflict on the API name.
fn definition_error(error: ObjectError) -> ContactsError {
    match error {
        ObjectError::Conflict("objects.duplicate_api_name") => ContactsError::validation(
            "api_name",
            "custom_field.api_name_conflict",
            "a custom field with this API name already exists for the target",
        ),
        other => engine_error(other),
    }
}

/// The longest value a field of this engine type holds, for the types that
/// take a maximum length.
fn type_length_limit(field_type: FieldType) -> Option<i32> {
    use platform_objects::values;
    match field_type {
        FieldType::Text => Some(values::TEXT_LIMIT),
        FieldType::LongText => Some(values::LONG_TEXT_LIMIT),
        FieldType::Email => Some(values::EMAIL_LIMIT),
        _ => None,
    }
}

/// The engine object a v1 target is.
fn object_of(target: crate::ContactCustomFieldTarget) -> &'static str {
    match target {
        crate::ContactCustomFieldTarget::Person => PERSON_OBJECT,
        crate::ContactCustomFieldTarget::Organisation => ORGANISATION_OBJECT,
    }
}

/// Whether the engine serves this workspace's people and organisations:
/// its migration is in the `engine` phase.
pub async fn engine_serves(
    store: &dyn crate::store::ContactsStore,
    tenant_id: Uuid,
) -> Result<bool, ContactsError> {
    let mut tx = store.begin(tenant_id, crate::store::Actor::System).await?;
    let engine = tx
        .engine_migration(tenant_id)
        .await?
        .is_some_and(|state| state.phase == crate::EngineMigrationPhase::Engine);
    tx.commit().await?;
    Ok(engine)
}

/// The v1 definition event an engine field event stands for, with its
/// payload, or `None` when the field is not a v1 definition.
///
/// `engine_event` is the engine event's type, `object` the object it names,
/// `field_id` the field it names (events published before the engine named
/// it carry none) and `version` the field version it reports; `field` is
/// the field with that name as it is now. A definition is what the v1 routes
/// read as one (`definition_from_field`), and its id is the field's. A field
/// update is a disable or an archive when the v1 settings name its version
/// as the one that change produced; any other update is an update.
pub fn definition_change(
    engine_event: &str,
    object: &str,
    field: &platform_objects::FieldDefinition,
    field_id: Option<Uuid>,
    version: i64,
) -> Option<(
    &'static str,
    crate::events::CustomFieldDefinitionEventPayload,
)> {
    use crate::events::{
        CUSTOM_FIELD_DEFINITION_ARCHIVED_V1, CUSTOM_FIELD_DEFINITION_CREATED_V1,
        CUSTOM_FIELD_DEFINITION_DISABLED_V1, CUSTOM_FIELD_DEFINITION_UPDATED_V1,
    };
    let applies_to = match object {
        PERSON_OBJECT => crate::ContactCustomFieldTarget::Person,
        ORGANISATION_OBJECT => crate::ContactCustomFieldTarget::Organisation,
        _ => return None,
    };
    // Another field, or one older than the event, is not the one that
    // changed: its name was taken again since.
    if field_id.is_some_and(|id| id != field.id) || version < 1 || field.version < version {
        return None;
    }
    // Only what a v1 client can read as a definition: nothing is announced
    // that the definition routes would not show.
    definition_from_field(Uuid::nil(), applies_to, field)?;
    let event_type = match engine_event {
        platform_objects::events::FIELD_CREATED_V1 => CUSTOM_FIELD_DEFINITION_CREATED_V1,
        platform_objects::events::FIELD_UPDATED_V1 => match V1FieldSettings::on(field) {
            Some(settings) if settings.archived_version == Some(version) => {
                CUSTOM_FIELD_DEFINITION_ARCHIVED_V1
            }
            Some(settings) if settings.disabled_versions.contains(&version) => {
                CUSTOM_FIELD_DEFINITION_DISABLED_V1
            }
            _ => CUSTOM_FIELD_DEFINITION_UPDATED_V1,
        },
        _ => return None,
    };
    Some((
        event_type,
        crate::events::CustomFieldDefinitionEventPayload {
            entity_id: field.id,
            applies_to,
            version,
        },
    ))
}

/// How many disable versions a field's v1 settings keep: the event
/// translator labels a disable correctly while it is fewer than this many
/// disables of the same field behind.
pub const LIFECYCLE_VERSIONS_KEPT: usize = 16;

/// What a v1 definition says that its engine field does not hold, kept in
/// the field's plugin settings ("Plugin settings" in docs/api/objects.md):
/// the v1 type (`json`, `textarea` and long `text` are all long text on
/// the engine), the validation schema as v1 took it, whether a unique
/// field was indexed (the engine indexes every unique field), and whether
/// a read-only field was disabled or archived, and when.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct V1FieldSettings {
    pub field_type: crate::ContactCustomFieldType,
    #[serde(default)]
    pub validation_schema: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indexed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The field versions v1 disables produced, newest last and at most
    /// [`LIFECYCLE_VERSIONS_KEPT`], so the event translator can tell those
    /// changes from updates ([`definition_change`]) even when it reads the
    /// field after later ones.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_versions: Vec<i64>,
    /// The field version a v1 archive produced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_version: Option<i64>,
}

impl V1FieldSettings {
    /// The settings that keep `definition`'s v1 details on its field.
    pub fn of(definition: &crate::ContactCustomFieldDefinition) -> Self {
        Self {
            field_type: definition.field_type,
            validation_schema: definition.validation_schema.clone(),
            indexed: Some(definition.indexed),
            disabled_at: definition.disabled_at,
            archived_at: definition.archived_at,
            disabled_versions: Vec::new(),
            archived_version: None,
        }
    }

    /// The settings `field` keeps, if they are v1's.
    pub fn on(field: &platform_objects::FieldDefinition) -> Option<Self> {
        field
            .plugin_settings
            .clone()
            .and_then(|settings| serde_json::from_value(settings).ok())
    }

    /// These settings, keeping the lifecycle versions `field` recorded.
    fn carrying(mut self, field: &platform_objects::FieldDefinition) -> Self {
        if let Some(kept) = Self::on(field) {
            self.disabled_versions = kept.disabled_versions;
            self.archived_version = kept.archived_version;
        }
        self
    }

    /// As the field keeps them: a JSON object.
    pub fn document(&self) -> Option<Value> {
        serde_json::to_value(self).ok().filter(Value::is_object)
    }
}

/// The v1 type an engine field reads as when its settings name none: a
/// field an administrator added on the engine after cutover. Types v1 has
/// no counterpart for (lookups, formulas and the like) are not v1 custom
/// fields.
fn v1_type(field: FieldType) -> Option<crate::ContactCustomFieldType> {
    use crate::ContactCustomFieldType as V1;
    Some(match field {
        FieldType::Text => V1::Text,
        FieldType::LongText => V1::Textarea,
        FieldType::Email => V1::Email,
        FieldType::Phone => V1::Phone,
        FieldType::Number => V1::Number,
        FieldType::Boolean => V1::Boolean,
        FieldType::Date => V1::Date,
        FieldType::DateTime => V1::DateTime,
        FieldType::Picklist => V1::Select,
        FieldType::MultiPicklist => V1::MultiSelect,
        _ => return None,
    })
}

/// The v1 definition an engine field is: a workspace `custom:` field the
/// engine has in service. The field decides what it can hold (name,
/// label, flags, options, governance, version and stamps, and whether it
/// is read-only); its settings add the v1 type, the schema as v1 took it
/// and, for a read-only field, whether it was disabled or archived. A
/// read-only field without that record reads as disabled when it became
/// read-only, and a field an administrator made editable again reads as
/// active, whatever its settings say.
pub fn definition_from_field(
    tenant_id: Uuid,
    target: crate::ContactCustomFieldTarget,
    field: &platform_objects::FieldDefinition,
) -> Option<crate::ContactCustomFieldDefinition> {
    use platform_objects::{DataClassification as Engine, DefinitionStatus, Origin};
    if field.origin != Origin::Workspace || field.status != DefinitionStatus::Active {
        return None;
    }
    let name = field.api_name.strip_prefix("custom:")?;
    let settings = V1FieldSettings::on(field);
    let field_type = match &settings {
        Some(settings) => settings.field_type,
        None => v1_type(field.field_type)?,
    };
    let (disabled_at, archived_at) = match (&settings, field.read_only) {
        (_, false) => (None, None),
        // Archiving disables too, as v1 records it: when it was disabled
        // (or archived, if it went straight there) and when archived.
        (
            Some(V1FieldSettings {
                archived_at: Some(at),
                disabled_at,
                ..
            }),
            true,
        ) => (Some(disabled_at.unwrap_or(*at)), Some(*at)),
        (
            Some(V1FieldSettings {
                disabled_at: Some(at),
                ..
            }),
            true,
        ) => (Some(*at), None),
        (_, true) => (Some(field.updated_at), None),
    };
    Some(crate::ContactCustomFieldDefinition {
        id: field.id,
        tenant_id,
        applies_to: target,
        api_name: format!("{name}__c"),
        label: field.label.clone(),
        description: field.description.clone(),
        field_type,
        required: field.required,
        unique_per_tenant: field.unique,
        // The engine indexes every unique field; v1 kept the flag apart.
        indexed: match settings.as_ref().and_then(|settings| settings.indexed) {
            Some(indexed) if field.unique => indexed,
            _ => field.indexed,
        },
        options: field
            .options
            .iter()
            .map(|option| option.value.clone())
            .collect(),
        validation_schema: settings
            .map(|settings| settings.validation_schema)
            .filter(Value::is_object)
            .unwrap_or_else(|| Value::Object(Map::new())),
        data_classification: match field.governance.data_classification {
            Some(Engine::Public) => crate::DataClassification::Public,
            Some(Engine::Personal) => crate::DataClassification::Personal,
            Some(Engine::Sensitive) => crate::DataClassification::Sensitive,
            Some(Engine::Internal) | None => crate::DataClassification::Internal,
        },
        purpose: field.governance.purpose.clone(),
        retention_days: field
            .governance
            .retention_days
            .and_then(|days| u32::try_from(days).ok()),
        encrypted: field.governance.encrypted,
        version: field.version,
        disabled_at,
        archived_at,
        created_at: field.created_at,
        updated_at: field.updated_at,
    })
}

impl Definitions {
    /// The custom fields of each object as stored, whoever may read them:
    /// for the migration, which reads the objects as the kernel's migrator.
    pub fn of_objects(
        tenant_id: Uuid,
        objects: &[(
            crate::ContactCustomFieldTarget,
            &platform_objects::ObjectDefinition,
        )],
    ) -> Self {
        let mut definitions = Self::default();
        for (target, object) in objects {
            definitions.by_object.insert(
                object.api_name.clone(),
                object
                    .fields
                    .iter()
                    .filter_map(|field| definition_from_field(tenant_id, *target, field))
                    .collect(),
            );
        }
        definitions
    }
}

impl Definitions {
    /// The custom fields of both objects as the member's `objects` sees
    /// them: fields whose read permission the member lacks are not listed,
    /// so their values are neither read nor written through v1. An object
    /// the member cannot see has none.
    pub async fn load(objects: &ObjectService, tenant_id: Uuid) -> Result<Self, ContactsError> {
        let mut definitions = Self::default();
        for (target, object) in [
            (crate::ContactCustomFieldTarget::Person, PERSON_OBJECT),
            (
                crate::ContactCustomFieldTarget::Organisation,
                ORGANISATION_OBJECT,
            ),
        ] {
            let fields = match objects.describe(object).await {
                Ok((described, _)) => described
                    .fields
                    .iter()
                    .filter_map(|field| definition_from_field(tenant_id, target, field))
                    .collect(),
                Err(ObjectError::NotFound) => Vec::new(),
                Err(other) => return Err(engine_error(other)),
            };
            definitions.by_object.insert(object.to_owned(), fields);
        }
        Ok(definitions)
    }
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

    fn engine_field(api_name: &str, field_type: FieldType) -> platform_objects::FieldDefinition {
        let at = chrono::DateTime::from_timestamp(1_700_000_000, 0).expect("a time");
        platform_objects::FieldDefinition {
            id: Uuid::now_v7(),
            object_id: Uuid::now_v7(),
            api_name: api_name.into(),
            label: "Field".into(),
            description: None,
            field_type,
            origin: platform_objects::Origin::Workspace,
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
            plugin_settings: None,
            position: 0,
            status: platform_objects::DefinitionStatus::Active,
            version: 3,
            created_at: at,
            created_by: None,
            updated_at: at,
            updated_by: None,
        }
    }

    fn settings(
        field_type: crate::ContactCustomFieldType,
        disabled: bool,
        archived: bool,
    ) -> Option<Value> {
        let at = chrono::DateTime::from_timestamp(1_600_000_000, 0);
        V1FieldSettings {
            field_type,
            validation_schema: serde_json::json!({"max_length": 40}),
            indexed: Some(false),
            disabled_at: if disabled { at } else { None },
            archived_at: if archived { at } else { None },
            disabled_versions: Vec::new(),
            archived_version: None,
        }
        .document()
    }

    #[test]
    fn field_events_translate_to_v1_definition_events() {
        use crate::events::*;
        use crate::ContactCustomFieldTarget::{Organisation, Person};
        use platform_objects::events::{FIELD_CREATED_V1, FIELD_DELETED_V1, FIELD_UPDATED_V1};
        let mut field = engine_field("custom:visits", FieldType::Number);
        let change = |event: &str, object: &str, field: &platform_objects::FieldDefinition, v| {
            definition_change(event, object, field, Some(field.id), v)
        };

        let (kind, payload) = change(FIELD_CREATED_V1, PERSON_OBJECT, &field, 1).expect("v1");
        assert_eq!(kind, CUSTOM_FIELD_DEFINITION_CREATED_V1);
        assert_eq!(
            (payload.entity_id, payload.applies_to, payload.version),
            (field.id, Person, 1)
        );
        let (_, payload) = change(FIELD_CREATED_V1, ORGANISATION_OBJECT, &field, 1).expect("v1");
        assert_eq!(payload.applies_to, Organisation);

        // A plain update, then the versions a disable and an archive produced.
        let mut kept = V1FieldSettings {
            field_type: crate::ContactCustomFieldType::Number,
            validation_schema: Value::Null,
            indexed: None,
            disabled_at: None,
            archived_at: None,
            disabled_versions: vec![4, 5],
            archived_version: Some(7),
        };
        field.version = 7;
        field.plugin_settings = kept.document();
        let kind_of = |field: &platform_objects::FieldDefinition, version| {
            change(FIELD_UPDATED_V1, PERSON_OBJECT, field, version).map(|c| c.0)
        };
        let kind = |version| kind_of(&field, version);
        assert_eq!(kind(3), Some(CUSTOM_FIELD_DEFINITION_UPDATED_V1));
        // Disabled twice: each is a disable, however late it is read.
        assert_eq!(kind(4), Some(CUSTOM_FIELD_DEFINITION_DISABLED_V1));
        assert_eq!(kind(5), Some(CUSTOM_FIELD_DEFINITION_DISABLED_V1));
        assert_eq!(kind(6), Some(CUSTOM_FIELD_DEFINITION_UPDATED_V1));
        assert_eq!(kind(7), Some(CUSTOM_FIELD_DEFINITION_ARCHIVED_V1));
        // A field older than the event is another field of the same name.
        assert_eq!(kind(8), None);
        // Archived straight away.
        kept.disabled_versions.clear();
        field.plugin_settings = kept.document();
        assert_eq!(
            kind_of(&field, 7),
            Some(CUSTOM_FIELD_DEFINITION_ARCHIVED_V1)
        );

        // Not v1 definitions: other objects, other fields, other events.
        assert!(change(FIELD_CREATED_V1, "custom:visit", &field, 1).is_none());
        assert!(change(FIELD_DELETED_V1, PERSON_OBJECT, &field, 7).is_none());
        assert!(change(FIELD_CREATED_V1, PERSON_OBJECT, &field, 0).is_none());
        let standard = engine_field("email", FieldType::Email);
        assert!(change(FIELD_CREATED_V1, PERSON_OBJECT, &standard, 1).is_none());
        let mut plugin = engine_field("custom:score", FieldType::Number);
        plugin.origin = platform_objects::Origin::Plugin;
        assert!(change(FIELD_CREATED_V1, PERSON_OBJECT, &plugin, 1).is_none());
    }

    #[test]
    fn only_fields_v1_can_read_are_announced() {
        use platform_objects::events::{FIELD_CREATED_V1, FIELD_UPDATED_V1};
        let field = engine_field("custom:visits", FieldType::Number);
        let announced = |field: &platform_objects::FieldDefinition| {
            definition_change(FIELD_UPDATED_V1, PERSON_OBJECT, field, Some(field.id), 1).is_some()
        };
        assert!(announced(&field));
        // A deleted field, and a type v1 has no definition for, are never
        // read as definitions, so they are not announced either.
        let mut deleted = field.clone();
        deleted.status = platform_objects::DefinitionStatus::Deleted;
        assert!(!announced(&deleted));
        let formula = engine_field("custom:total", FieldType::Formula);
        assert!(!announced(&formula));

        // An event names its field: another field that took the name since
        // is not the one that changed, whatever its version. Events from
        // before the engine named the field fall back on the version.
        let mut renamed = field.clone();
        renamed.id = Uuid::now_v7();
        renamed.version = 9;
        let change = |id| definition_change(FIELD_CREATED_V1, PERSON_OBJECT, &renamed, id, 1);
        assert!(change(Some(field.id)).is_none());
        assert!(change(Some(renamed.id)).is_some());
        assert!(change(None).is_some());
    }

    #[test]
    fn engine_fields_read_as_v1_definitions() {
        use crate::ContactCustomFieldTarget::Person;
        use crate::ContactCustomFieldType as V1;
        let tenant = Uuid::now_v7();
        let read = |field: &platform_objects::FieldDefinition| {
            definition_from_field(tenant, Person, field).expect("a v1 definition")
        };
        let kept = chrono::DateTime::from_timestamp(1_600_000_000, 0);

        // Settings give the v1 type and schema the field cannot hold.
        let mut profile = engine_field("custom:profile", FieldType::LongText);
        profile.plugin_settings = settings(V1::Json, false, false);
        let definition = read(&profile);
        assert_eq!(definition.api_name, "profile__c");
        assert_eq!(definition.field_type, V1::Json);
        assert_eq!(
            definition.validation_schema,
            serde_json::json!({"max_length": 40})
        );
        assert!(definition.is_active());
        assert_eq!((definition.id, definition.version), (profile.id, 3));

        // Without settings, the type follows the field's.
        let notes = engine_field("custom:notes", FieldType::LongText);
        assert_eq!(read(&notes).field_type, V1::Textarea);
        assert_eq!(read(&notes).validation_schema, serde_json::json!({}));

        // A read-only field was disabled or archived, as its settings say.
        let mut frozen = engine_field("custom:code", FieldType::Text);
        frozen.read_only = true;
        frozen.plugin_settings = settings(V1::Text, false, true);
        // An archived definition was disabled no later than it was archived.
        let archived = read(&frozen);
        assert_eq!((archived.disabled_at, archived.archived_at), (kept, kept));
        frozen.plugin_settings = settings(V1::Text, true, false);
        let disabled = read(&frozen);
        assert_eq!((disabled.disabled_at, disabled.archived_at), (kept, None));
        // Without a record, it was disabled when it became read-only.
        frozen.plugin_settings = None;
        assert_eq!(read(&frozen).disabled_at, Some(frozen.updated_at));
        // One an administrator made editable again is active, whatever
        // its settings say.
        frozen.read_only = false;
        frozen.plugin_settings = settings(V1::Text, true, false);
        assert!(read(&frozen).is_active());

        // v1 kept a unique field's index flag apart; the engine indexes it.
        let mut badge = engine_field("custom:badge", FieldType::Text);
        badge.unique = true;
        badge.indexed = true;
        badge.plugin_settings = settings(V1::Text, false, false);
        assert!(!read(&badge).indexed);
        // Settings that are not v1's read as none.
        badge.plugin_settings = Some(serde_json::json!({"unexpected": true}));
        assert!(read(&badge).indexed);

        // Not v1 custom fields: the plugin's own, other plugins', retired
        // ones and types v1 has no counterpart for.
        let mut own = engine_field("platform.contacts:email", FieldType::Email);
        own.origin = platform_objects::Origin::Plugin;
        let extension = engine_field("example.loyalty:tier", FieldType::Text);
        let mut retired = engine_field("custom:old", FieldType::Text);
        retired.status = platform_objects::DefinitionStatus::Deleted;
        let lookup = engine_field("custom:account", FieldType::Lookup);
        for field in [own, extension, retired, lookup] {
            assert!(
                definition_from_field(tenant, Person, &field).is_none(),
                "{} is not a v1 custom field",
                field.api_name
            );
        }
    }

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
    fn extension_values_over_the_stored_limit_are_refused_as_v1_refuses_them() {
        // Each field takes 2,000 characters, valid by its own schema; together
        // they pass the stored limit.
        let fields = (0..17)
            .map(|index| {
                format!(
                    r#"
[[extensions.fields]]
host = "platform.contacts"
target = "platform.contacts.person"
key = "long{index}"
label = "Long {index}"
field_type = "text"
max_length = 2000
read_permission = "notes.fields"
write_permission = "notes.fields"
"#
                )
            })
            .collect::<String>();
        let manifest = plugin_contract::Manifest::parse_toml(&format!(
            r#"
manifest_version = 1
id = "example.notes"
name = "Notes"
version = "0.1.0"
description = "Notes"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[dependencies."platform.contacts"]
version = ">=0.1.0,<0.2.0"
reasons = ["extension"]

[[permissions]]
id = "notes.fields"
description = "Notes fields"
{fields}"#
        ))
        .expect("manifest");
        let host = plugin_contract::Manifest::parse_toml(include_str!("../../plugin.toml"))
            .expect("the Contacts manifest");
        let catalog = platform_extensions::ExtensionCatalog::from_manifests([&host, &manifest]);
        let values = (0..17)
            .map(|index| {
                (
                    format!("example.notes.long{index}"),
                    Value::String("x".repeat(2000)),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let patch = catalog
            .validate_patch(crate::PERSON_RESOURCE, &values, &|_: &str, _: &str| true)
            .expect("valid by each field's own schema");
        let refused = extension_body(&patch, &Default::default(), &mut Map::new())
            .expect_err("over the stored limit");
        assert!(
            matches!(&refused, ContactsError::Validation(issues)
                if issues.iter().any(|issue| issue.code == "extension.values_too_large")),
            "{refused:?}"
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
