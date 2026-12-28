//! Object and field definitions, their inputs, and records.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Who defined an object or field (ADR 0015). Kernel standard fields are not
/// stored as definitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Workspace,
    Plugin,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Plugin => "plugin",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "workspace" => Some(Self::Workspace),
            "plugin" => Some(Self::Plugin),
            _ => None,
        }
    }
}

/// The organisation-wide default for records of an object (sharing, #286).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SharingModel {
    Private,
    Read,
    #[default]
    ReadWrite,
}

impl SharingModel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Read => "read",
            Self::ReadWrite => "read_write",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "private" => Some(Self::Private),
            "read" => Some(Self::Read),
            "read_write" => Some(Self::ReadWrite),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefinitionStatus {
    Active,
    Deleted,
}

impl DefinitionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Deleted => "deleted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "deleted" => Some(Self::Deleted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Text,
    LongText,
    Email,
    Phone,
    Url,
    Number,
    Currency,
    Percent,
    Boolean,
    Date,
    DateTime,
    Picklist,
    MultiPicklist,
    Lookup,
    /// Computed from a formula when read (ADR 0021).
    Formula,
    /// A required lookup to the record's master: the master controls the
    /// record's sharing, and deleting or restoring the master deletes or
    /// restores its details with it.
    MasterDetail,
    /// A summary of the master's detail records, kept on the master
    /// (ADR 0026).
    Rollup,
    /// A reference to a record of any object in the field's allowlist
    /// (ADR 0033 §1).
    RelatedTo,
    /// Free-form tags (ADR 0035 G7): up to 50 distinct values of up to 80
    /// characters, compared without case.
    TextList,
    /// A postal address (ADR 0041): street lines, locality, region,
    /// postcode, an ISO 3166-1 alpha-2 country and optional coordinates,
    /// stored as one object and indexed per part.
    Address,
    /// An ordered list of images, each with an optional caption (ADR 0055).
    /// The value holds references; the images are sealed files.
    Photos,
    /// One image of a signature, with the signer's name and the time it was
    /// signed (ADR 0055).
    Signature,
}

impl FieldType {
    pub const ALL: [FieldType; 22] = [
        Self::Text,
        Self::LongText,
        Self::Email,
        Self::Phone,
        Self::Url,
        Self::Number,
        Self::Currency,
        Self::Percent,
        Self::Boolean,
        Self::Date,
        Self::DateTime,
        Self::Picklist,
        Self::MultiPicklist,
        Self::Lookup,
        Self::Formula,
        Self::MasterDetail,
        Self::Rollup,
        Self::RelatedTo,
        Self::TextList,
        Self::Address,
        Self::Photos,
        Self::Signature,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::LongText => "long_text",
            Self::Email => "email",
            Self::Phone => "phone",
            Self::Url => "url",
            Self::Number => "number",
            Self::Currency => "currency",
            Self::Percent => "percent",
            Self::Boolean => "boolean",
            Self::Date => "date",
            Self::DateTime => "date_time",
            Self::Picklist => "picklist",
            Self::MultiPicklist => "multi_picklist",
            Self::Lookup => "lookup",
            Self::Formula => "formula",
            Self::MasterDetail => "master_detail",
            Self::Rollup => "rollup",
            Self::RelatedTo => "related_to",
            Self::TextList => "text_list",
            Self::Address => "address",
            Self::Photos => "photos",
            Self::Signature => "signature",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// Whether the field points to a record of one object: a lookup or a
    /// master-detail field. Only these can be followed by formulas and
    /// queries, and only these have a `reference_object`.
    pub fn is_reference(self) -> bool {
        matches!(self, Self::Lookup | Self::MasterDetail)
    }

    /// Whether the field's value is a reference to another record kept in
    /// the references index: a lookup, a master-detail or a related-to
    /// field.
    pub fn holds_reference(self) -> bool {
        matches!(self, Self::Lookup | Self::MasterDetail | Self::RelatedTo)
    }

    /// Whether the value refers to sealed files the record holds (ADR 0055),
    /// which only the engine writes. Such a field is never unique, indexed,
    /// searchable, required, defaulted, filtered, sorted, imported or set by
    /// an automation, and no released app can create one.
    pub fn holds_files(self) -> bool {
        matches!(self, Self::Photos | Self::Signature)
    }

    pub fn is_textual(self) -> bool {
        matches!(
            self,
            Self::Text | Self::LongText | Self::Email | Self::Phone | Self::Url
        )
    }

    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Number | Self::Currency | Self::Percent)
    }

    /// Whether values of this type may be declared unique.
    pub fn may_be_unique(self) -> bool {
        matches!(
            self,
            Self::Text | Self::Email | Self::Phone | Self::Url | Self::Number
        )
    }

    /// Picklists are always indexed, as Salesforce filters on them by
    /// default, and so are text lists, per value (ADR 0035 G7), and
    /// addresses, per part (ADR 0041).
    pub fn always_indexed(self) -> bool {
        matches!(
            self,
            Self::Picklist | Self::MultiPicklist | Self::TextList | Self::Address
        )
    }

    /// Whether the field's text may feed full-text search: the textual
    /// types, and addresses through their lines (ADR 0041).
    pub fn may_be_searchable(self) -> bool {
        self.is_textual() || self == Self::Address
    }
}

/// What happens to a lookup when the record it points to is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DeleteBehaviour {
    /// The lookup is cleared on every referencing record.
    #[default]
    Clear,
    /// Deleting the target is refused while records point to it.
    Restrict,
}

/// How a roll-up summary field summarises the detail records (ADR 0026).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RollupFunction {
    Count,
    Sum,
    Min,
    Max,
}

impl RollupFunction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::Sum => "sum",
            Self::Min => "min",
            Self::Max => "max",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "count" => Some(Self::Count),
            "sum" => Some(Self::Sum),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            _ => None,
        }
    }
}

/// What a roll-up summary field summarises: the detail records reached
/// through a master-detail field, and the detail field it aggregates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rollup {
    pub function: RollupFunction,
    /// The master-detail field on the detail object.
    #[serde(skip)]
    pub relationship_id: Uuid,
    /// The summarised detail field; none for a count.
    #[serde(skip)]
    pub field_id: Option<Uuid>,
    /// API names, resolved for callers.
    pub object: String,
    pub relationship: String,
    pub field: Option<String>,
}

/// The roll-up of a new roll-up summary field, by API names.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateRollup {
    pub function: RollupFunction,
    /// The detail object.
    pub object: String,
    /// Its master-detail field pointing to this object.
    pub relationship: String,
    /// The detail field to sum, or to take the minimum or maximum of.
    #[serde(default)]
    pub field: Option<String>,
}

impl DeleteBehaviour {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Restrict => "restrict",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "clear" => Some(Self::Clear),
            "restrict" => Some(Self::Restrict),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PicklistOption {
    pub value: String,
    pub label: String,
    #[serde(default = "active_by_default")]
    pub active: bool,
    #[serde(default)]
    pub default: bool,
    /// Whether the value closes the record, and how (ADR 0037 §1).
    #[serde(default)]
    pub outcome: OptionOutcome,
    /// A percentage, 0 to 100, the value carries: how likely a record
    /// there is to end well, say (ADR 0037 §1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u8>,
    /// A value the workspace added to a plugin's extensible picklist (ADR
    /// 0045 E7); plugin upgrades keep it. The engine sets it, never the
    /// caller: only on a plugin's field does it mean anything.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub workspace: bool,
}

/// What a picklist value means for the record's progress (ADR 0037 §1). A
/// value other than `open` is closed: the path groups it last and the
/// board hides it unless asked. The names are domain-neutral: a delivery
/// may call them delivered and called off, a ticket resolved and rejected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionOutcome {
    #[default]
    Open,
    Positive,
    Negative,
}

impl OptionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Positive => "positive",
            Self::Negative => "negative",
        }
    }

    pub fn is_closed(self) -> bool {
        self != Self::Open
    }
}

fn active_by_default() -> bool {
    true
}

/// When a form or record page shows a field (ADR 0045 E5): only while
/// the record's value of `field`, a picklist of the same object, is one of
/// `values`. It is presentation, not access: the API, queries, reports,
/// the assistant bridge and exports still read the field, which keeps its
/// value when the picklist changes. A required field that is not shown is
/// not required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownFor {
    /// The picklist's API name.
    pub field: String,
    /// Some of its values, in the picklist's order.
    pub values: Vec<String>,
}

impl ShownFor {
    /// Whether a record whose picklist value is `value` shows the field.
    /// A record without a value of the picklist shows none of its fields.
    pub fn shows(&self, value: Option<&Value>) -> bool {
        value
            .and_then(Value::as_str)
            .is_some_and(|value| self.values.iter().any(|shown| shown == value))
    }
}

/// The most values a field's `shown_for` names (ADR 0045 E5), as many as a
/// picklist holds.
pub const SHOWN_FOR_VALUES_MAX: usize = crate::values::OPTIONS_MAX;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldDefinition {
    pub id: Uuid,
    pub object_id: Uuid,
    pub api_name: String,
    pub label: String,
    pub description: Option<String>,
    pub field_type: FieldType,
    pub origin: Origin,
    pub required: bool,
    pub unique: bool,
    pub indexed: bool,
    pub searchable: bool,
    /// Whether changes are kept in record history (ADR 0017).
    pub track_history: bool,
    pub max_length: Option<i32>,
    pub scale: Option<i32>,
    pub options: Vec<PicklistOption>,
    pub default_value: Option<Value>,
    #[serde(skip)]
    pub reference_object_id: Option<Uuid>,
    /// API name of the object a lookup points to, resolved for callers.
    pub reference_object: Option<String>,
    /// The objects a related-to field may point to, in the order given
    /// (ADR 0033 §1); empty for every other type.
    #[serde(skip)]
    pub reference_object_ids: Vec<Uuid>,
    /// Their API names, resolved for callers, in the same order.
    pub reference_objects: Vec<String>,
    pub delete_behaviour: Option<DeleteBehaviour>,
    /// A lookup to its own object that forms a hierarchy (ADR 0045 E3):
    /// a write that would make a cycle, or a chain deeper than
    /// [`HIERARCHY_MAX_DEPTH`], is refused.
    pub hierarchy: bool,
    /// The picklist values for which forms show the field (ADR 0045 E5).
    pub shown_for: Option<ShownFor>,
    /// A plugin's picklist to which the workspace may add its own values,
    /// and whose own values it may deactivate (ADR 0045 E7). Only the
    /// plugin's manifest sets it.
    pub extensible: bool,
    /// A query-language condition on the target object that a lookup's
    /// new values must meet (ADR 0028).
    pub lookup_filter: Option<String>,
    /// The formula of a formula field (ADR 0021).
    pub formula: Option<String>,
    /// The type a formula or roll-up summary field gives.
    pub formula_type: Option<FieldType>,
    /// What a roll-up summary field summarises (ADR 0026).
    pub rollup: Option<Rollup>,
    /// The permission a member needs to read the field's values (G5);
    /// `None` lets everyone who reads the record read them.
    pub read_permission: Option<String>,
    /// The permission a member needs, on top of reading the field, to
    /// change its values (G5); `None` lets everyone who edits the record.
    pub write_permission: Option<String>,
    /// What the field holds and why (ADR 0035 G9). Declarations only.
    pub governance: FieldGovernance,
    /// Values are shown but no member changes them, administrators
    /// included; only an import sets them (ADR 0035 slice 3).
    #[serde(default)]
    pub read_only: bool,
    /// Settings the plugin that declared the field's object keeps for the
    /// field, as a JSON object the engine stores and never reads ("Plugin
    /// settings" in docs/api/objects.md). Only that plugin's own routes and
    /// the migrator write it; it never leaves the server.
    #[serde(skip)]
    pub plugin_settings: Option<Value>,
    pub position: i32,
    pub status: DefinitionStatus,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
}

impl FieldDefinition {
    /// Whether values are written to the typed index pivot. Roll-up
    /// summaries always are, so they can be filtered and sorted on.
    pub fn is_indexed(&self) -> bool {
        if self.field_type == FieldType::Rollup {
            return true;
        }
        !matches!(
            self.field_type,
            FieldType::Lookup | FieldType::MasterDetail | FieldType::RelatedTo | FieldType::Formula
        ) && (self.indexed || self.unique || self.field_type.always_indexed())
    }

    pub fn is_active(&self) -> bool {
        self.status == DefinitionStatus::Active
    }

    /// The type of the values a field holds: a formula or roll-up summary
    /// by its result type.
    pub fn value_type(&self) -> FieldType {
        match self.field_type {
            FieldType::Formula | FieldType::Rollup => {
                self.formula_type.unwrap_or(FieldType::Number)
            }
            other => other,
        }
    }

    /// The field as its values are validated and indexed: a formula or
    /// roll-up summary as a field of its result type.
    pub fn as_value_field(&self) -> std::borrow::Cow<'_, FieldDefinition> {
        if matches!(self.field_type, FieldType::Formula | FieldType::Rollup) {
            let mut result = self.clone();
            result.field_type = self.value_type();
            std::borrow::Cow::Owned(result)
        } else {
            std::borrow::Cow::Borrowed(self)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ObjectDefinition {
    pub id: Uuid,
    pub api_name: String,
    pub label: String,
    pub plural_label: String,
    pub description: Option<String>,
    pub origin: Origin,
    pub owner_plugin: Option<String>,
    pub key_prefix: String,
    pub name_label: String,
    pub sharing_model: SharingModel,
    /// Whether managers see and edit what their reports own (ADR 0016).
    pub grant_hierarchy: bool,
    /// Whether record history keeps lifecycle, name and owner changes and
    /// those of tracked fields (ADR 0017).
    pub track_history: bool,
    pub searchable: bool,
    pub in_navigation: bool,
    /// Whether records show and take the standard Notes field (ADR 0051
    /// §4). Turned off, notes are hidden everywhere and cannot be written,
    /// and what records hold is kept for when they are turned on again.
    pub notes_enabled: bool,
    /// The picklist field whose values the record page shows as a path
    /// and the board groups by (ADR 0037 §2), by API name.
    pub path_field: Option<String>,
    /// The date or date-time field that says when a record is scheduled
    /// (ADR 0041 §4), by API name: lists offer Reschedule for it.
    pub calendar_start: Option<String>,
    /// The field, of the start's type, where a scheduled record ends;
    /// rescheduling moves it by as much as the start.
    pub calendar_end: Option<String>,
    /// The fields the record name is composed from (ADR 0035 G17); the
    /// engine then writes the name itself.
    pub name_from: Option<NameFrom>,
    /// How the engine numbers record names (ADR 0045 E4); it then writes
    /// every new record's name itself.
    #[serde(default)]
    pub name_auto: Option<NameAuto>,
    /// The records a synced device always keeps in full (ADR 0041 §8);
    /// only a plugin's manifest declares one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_pin: Option<crate::device_pins::DevicePin>,
    pub status: DefinitionStatus,
    /// Whether the object is out of service because its owning plugin is
    /// not enabled in the workspace (ADR 0033 §2). A suspended object is
    /// not active: it reads as missing everywhere, and its records and
    /// definitions are kept unchanged until the plugin is enabled again.
    #[serde(skip)]
    pub suspended: bool,
    /// A plugin object kept out of service until its plugin wakes it (ADR
    /// 0035 G11): it stays suspended when the plugin is enabled.
    #[serde(skip)]
    pub dormant: bool,
    /// The record resource a plugin object serves (ADR 0035 G6), such as
    /// `platform.contacts.person`: other plugins' extension fields for it
    /// become fields of this object.
    #[serde(skip)]
    pub resource: Option<String>,
    /// API names of fields out of service with the plugin that added them
    /// (ADR 0035 G6). They are not among `fields`, like deleted ones, but
    /// records keep their values until the plugin comes back.
    #[serde(skip)]
    pub suspended_fields: std::collections::BTreeSet<String>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    /// Active fields in display order; empty in listings.
    pub fields: Vec<FieldDefinition>,
}

impl ObjectDefinition {
    /// Whether the object is in service: not deleted, and not suspended
    /// with its plugin.
    pub fn is_active(&self) -> bool {
        self.status == DefinitionStatus::Active && !self.suspended
    }

    /// Whether a plugin owns the definition, so only its installation may
    /// change it (ADR 0033 §2).
    pub fn is_plugin_owned(&self) -> bool {
        self.origin == Origin::Plugin
    }

    pub fn field(&self, api_name: &str) -> Option<&FieldDefinition> {
        self.fields
            .iter()
            .find(|field| field.api_name == api_name && field.is_active())
    }

    /// The active master-detail fields, the first created first.
    pub fn masters(&self) -> Vec<&FieldDefinition> {
        let mut masters: Vec<&FieldDefinition> = self
            .fields
            .iter()
            .filter(|field| field.is_active() && field.field_type == FieldType::MasterDetail)
            .collect();
        masters.sort_by_key(|field| field.id);
        masters
    }

    /// The master-detail field that controls the record's sharing: the
    /// first one created (ADR 0025).
    pub fn primary_master(&self) -> Option<&FieldDefinition> {
        self.masters().into_iter().next()
    }
}

/// A new workspace object. `name` is the short name; the engine qualifies it
/// as `custom:<name>`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateObject {
    pub name: String,
    pub label: String,
    pub plural_label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub name_label: Option<String>,
    #[serde(default)]
    pub sharing_model: Option<SharingModel>,
    #[serde(default)]
    pub grant_hierarchy: Option<bool>,
    #[serde(default)]
    pub track_history: Option<bool>,
    #[serde(default)]
    pub searchable: Option<bool>,
    #[serde(default)]
    pub in_navigation: Option<bool>,
    /// Whether records have the standard Notes field; on by default (ADR
    /// 0051 §4).
    #[serde(default)]
    pub notes_enabled: Option<bool>,
}

/// A partial change to an object definition.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateObject {
    pub expected_version: i64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub plural_label: Option<String>,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub name_label: Option<String>,
    #[serde(default)]
    pub sharing_model: Option<SharingModel>,
    #[serde(default)]
    pub grant_hierarchy: Option<bool>,
    #[serde(default)]
    pub track_history: Option<bool>,
    #[serde(default)]
    pub searchable: Option<bool>,
    #[serde(default)]
    pub in_navigation: Option<bool>,
    /// Turns the standard Notes field on or off (ADR 0051 §4); turning it
    /// off hides what records hold without clearing it.
    #[serde(default)]
    pub notes_enabled: Option<bool>,
    /// The path field's API name, or `null` to have none (ADR 0037 §2).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub path_field: Option<Option<String>>,
    /// The fields the name is composed from, or `null` to let members write
    /// it again (ADR 0035 G17).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub name_from: Option<Option<NameFrom>>,
    /// How new records' names are numbered, or `null` to let members write
    /// names again (ADR 0045 E4).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub name_auto: Option<Option<NameAuto>>,
    /// The date or date-time field records start on, or `null` for none,
    /// which clears the end too (ADR 0041 §4).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub calendar_start: Option<Option<String>>,
    /// Another field of the start's type that records end on, or `null`
    /// for none (ADR 0041 §4).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub calendar_end: Option<Option<String>>,
}

/// Characters in an auto-numbered name's prefix.
pub const NAME_AUTO_PREFIX_MAX: usize = 10;
/// The most digits an auto-numbered name is padded to.
pub const NAME_AUTO_DIGITS_MAX: u8 = 10;
/// Marks a name a device gave offline, between the prefix and the number,
/// until the server numbers the record (ADR 0045 E4).
pub const NAME_AUTO_PROVISIONAL: char = '~';

/// Record names numbered by the engine (ADR 0045 E4): `prefix` then the
/// object's next number, padded with zeros to `digits`. A number with more
/// digits is written in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameAuto {
    #[serde(default)]
    pub prefix: String,
    pub digits: u8,
}

impl NameAuto {
    /// The name of the object's `number`th record.
    pub fn name(&self, number: u64) -> String {
        format!(
            "{}{number:0width$}",
            self.prefix,
            width = usize::from(self.digits)
        )
    }

    /// The name a device gives its `number`th offline record. The server
    /// gives the record its number when it syncs.
    pub fn provisional(&self, number: u64) -> String {
        format!(
            "{}{NAME_AUTO_PROVISIONAL}{number:0width$}",
            self.prefix,
            width = usize::from(self.digits)
        )
    }

    /// The number in a name this declaration made, so imported records'
    /// numbers are not handed out again.
    pub fn number(&self, name: &str) -> Option<u64> {
        let digits = name.strip_prefix(self.prefix.as_str())?;
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok()
    }
}

/// A record name composed from two or three of the object's own text fields
/// (ADR 0035 G17): their non-empty values, trimmed, joined by `separator`,
/// and cut to 255 characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameFrom {
    /// Field API names, in order.
    pub fields: Vec<String>,
    #[serde(default = "NameFrom::default_separator")]
    pub separator: String,
}

impl NameFrom {
    pub fn default_separator() -> String {
        " ".to_owned()
    }

    /// The name these fields make from `values`, or `None` when all are
    /// empty.
    pub fn compose(&self, values: &BTreeMap<String, Value>) -> Option<String> {
        let parts: Vec<&str> = self
            .fields
            .iter()
            .filter_map(|field| values.get(field).and_then(Value::as_str))
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            return None;
        }
        Some(parts.join(&self.separator).chars().take(255).collect())
    }
}

/// Reads an update field that may be left out (keep the value), `null`
/// (clear it) or a value (set it). Serde reads `null` as "left out" for a
/// plain `Option<Option<_>>`, so clearing needs this.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// A new workspace field. `name` is the short name; the engine qualifies it
/// as `custom:<name>`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateField {
    pub name: String,
    pub label: String,
    pub field_type: FieldType,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub unique: bool,
    #[serde(default)]
    pub indexed: bool,
    #[serde(default)]
    pub searchable: bool,
    #[serde(default)]
    pub track_history: bool,
    #[serde(default)]
    pub max_length: Option<i32>,
    #[serde(default)]
    pub scale: Option<i32>,
    #[serde(default)]
    pub options: Vec<PicklistOption>,
    #[serde(default)]
    pub default_value: Option<Value>,
    /// The API name of the object a lookup points to.
    #[serde(default)]
    pub reference_object: Option<String>,
    /// The API names of the objects a related-to field may point to: 1 to
    /// 10 distinct active objects (ADR 0033 §1).
    #[serde(default)]
    pub reference_objects: Option<Vec<String>>,
    #[serde(default)]
    pub delete_behaviour: Option<DeleteBehaviour>,
    /// A lookup to its own object that forms a hierarchy (ADR 0045 E3).
    #[serde(default)]
    pub hierarchy: bool,
    /// Show the field only for some values of a picklist of the same
    /// object (ADR 0045 E5).
    #[serde(default)]
    pub shown_for: Option<ShownFor>,
    /// Whether the workspace may add values to a plugin's picklist (ADR
    /// 0045 E7). Only a plugin's manifest sets it, so the API never reads it.
    #[serde(skip)]
    pub extensible: bool,
    /// A condition on the target object that a lookup's values must meet,
    /// in the query language's WHERE syntax (ADR 0028).
    #[serde(default)]
    pub lookup_filter: Option<String>,
    /// The formula of a formula field.
    #[serde(default)]
    pub formula: Option<String>,
    /// The type a formula field gives: text, number, currency, percent,
    /// boolean, date or date_time.
    #[serde(default)]
    pub formula_type: Option<FieldType>,
    /// What a roll-up summary field summarises.
    #[serde(default)]
    pub rollup: Option<CreateRollup>,
    /// The permission id a member needs to read the field (G5).
    #[serde(default)]
    pub read_permission: Option<String>,
    /// The permission id a member needs to change the field (G5).
    #[serde(default)]
    pub write_permission: Option<String>,
    /// What the field holds and why (ADR 0035 G9).
    #[serde(default)]
    pub governance: FieldGovernance,
    /// Shown but never changed by members (ADR 0035 slice 3).
    #[serde(default)]
    pub read_only: bool,
    /// The declaring plugin's settings for the field. Never from a request
    /// body: only that plugin's own routes set it.
    #[serde(skip)]
    pub plugin_settings: Option<Value>,
}

/// The most levels a hierarchy lookup's chain may have, the record itself
/// included (ADR 0045 E3).
pub const HIERARCHY_MAX_DEPTH: usize = 10;

/// A partial change to a field. The type, uniqueness, lookup target and
/// whether a lookup forms a hierarchy are fixed once a field exists.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateField {
    pub expected_version: i64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub required: Option<bool>,
    #[serde(default)]
    pub indexed: Option<bool>,
    #[serde(default)]
    pub searchable: Option<bool>,
    #[serde(default)]
    pub track_history: Option<bool>,
    #[serde(default)]
    pub max_length: Option<i32>,
    #[serde(default)]
    pub options: Option<Vec<PicklistOption>>,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub default_value: Option<Option<Value>>,
    #[serde(default)]
    pub position: Option<i32>,
    /// A new formula for a formula field.
    #[serde(default)]
    pub formula: Option<String>,
    /// A new lookup filter, or `null` to remove it (ADR 0028).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub lookup_filter: Option<Option<String>>,
    /// When forms show the field, or `null` to show it always (ADR 0045
    /// E5).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub shown_for: Option<Option<ShownFor>>,
    /// A new allowlist for a related-to field, replacing the old one. An
    /// object taken out keeps the values that point to it; new values to
    /// it are refused (ADR 0033 §1).
    #[serde(default)]
    pub reference_objects: Option<Vec<String>>,
    /// A new read permission, or `null` to remove it (G5).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub read_permission: Option<Option<String>>,
    /// A new write permission, or `null` to remove it (G5).
    #[serde(default, deserialize_with = "crate::model::present")]
    pub write_permission: Option<Option<String>>,
    /// New governance declarations, replacing the old ones (G9).
    #[serde(default)]
    pub governance: Option<FieldGovernance>,
    /// Makes the field read-only, or editable again.
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Replaces the declaring plugin's settings for the field; `Some(None)`
    /// removes them. Never from a request body.
    #[serde(skip)]
    pub plugin_settings: Option<Option<Value>>,
}

/// How sensitive a field's values are (ADR 0035 G9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataClassification {
    Public,
    Internal,
    Personal,
    Sensitive,
}

/// A field's data-governance declarations (ADR 0035 G9): what it holds,
/// why it is kept, for how long, and whether it is stored encrypted.
/// They are declarations for administrators and exports; the engine
/// checks that they are consistent but enforces neither retention nor
/// encryption yet. A field without a classification is unclassified.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldGovernance {
    #[serde(default)]
    pub data_classification: Option<DataClassification>,
    /// Why the values are processed. Required for classified fields that
    /// are not public.
    #[serde(default)]
    pub purpose: Option<String>,
    /// How many days the values are meant to be kept.
    #[serde(default)]
    pub retention_days: Option<i32>,
    /// Whether the values are declared as stored encrypted. Required for
    /// sensitive fields.
    #[serde(default)]
    pub encrypted: bool,
}

impl FieldGovernance {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Effective access to one object, from object permissions and system
/// permissions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessFlags {
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub create: bool,
    #[serde(default)]
    pub edit: bool,
    #[serde(default)]
    pub delete: bool,
    #[serde(default)]
    pub view_all: bool,
    #[serde(default)]
    pub modify_all: bool,
    /// Customising the object (ADR 0035 G10): adding, changing and
    /// retiring its workspace fields, validation rules, quick actions and
    /// automations. It grants nothing on records, and record grants never
    /// imply it; `objects.manage` does, on every object.
    #[serde(default)]
    pub customise: bool,
}

impl AccessFlags {
    /// Every grant on records. Customising is not one of them.
    pub const FULL: Self = Self {
        read: true,
        create: true,
        edit: true,
        delete: true,
        view_all: true,
        modify_all: true,
        customise: false,
    };

    /// Each grant implies the weaker ones, as in Salesforce.
    pub fn normalised(self) -> Self {
        let modify_all = self.modify_all;
        let view_all = self.view_all || modify_all;
        let delete = self.delete || modify_all;
        let edit = self.edit || delete;
        let create = self.create;
        let read = self.read || create || edit || view_all;
        Self {
            read,
            create,
            edit,
            delete,
            view_all,
            modify_all,
            customise: self.customise,
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self {
            read: self.read || other.read,
            create: self.create || other.create,
            edit: self.edit || other.edit,
            delete: self.delete || other.delete,
            view_all: self.view_all || other.view_all,
            modify_all: self.modify_all || other.modify_all,
            customise: self.customise || other.customise,
        }
        .normalised()
    }
}

/// An object permission row for one role.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RolePermission {
    pub role_id: Uuid,
    pub access: AccessFlags,
}

/// A record of any engine object. Standard fields are typed; custom values
/// are keyed by field API name and already normalised.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: Uuid,
    pub object_id: Uuid,
    pub public_id: String,
    pub name: String,
    /// The standard Notes field (ADR 0051 §4): long text kept on the record
    /// itself. Readers see it only while the object has notes turned on.
    pub notes: Option<String>,
    pub owner_id: Option<Uuid>,
    pub record_type_id: Option<Uuid>,
    pub values: BTreeMap<String, Value>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
    pub touched_at: DateTime<Utc>,
    pub archived_at: Option<DateTime<Utc>>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// Who deleted a record in the recycle bin (ADR 0056 §3); `None` for
    /// the system, or when it is not known.
    pub deleted_by: Option<Uuid>,
}

/// One typed value in the index pivot.
#[derive(Debug, Clone, PartialEq)]
pub enum IndexValue {
    Text(String),
    Number(f64),
    Time(DateTime<Utc>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub field_id: Uuid,
    pub value: IndexValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniqueEntry {
    pub field_id: Uuid,
    pub value_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceEntry {
    pub field_id: Uuid,
    pub target_id: Uuid,
}

/// The pivot rows that index one record.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecordIndex {
    pub entries: Vec<IndexEntry>,
    pub uniques: Vec<UniqueEntry>,
    pub references: Vec<ReferenceEntry>,
    /// Global search terms (ADR 0020).
    pub search: Vec<crate::search::SearchTerm>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordStatus {
    /// Live records that are not archived: what lists show by default.
    #[default]
    Active,
    /// Live records that are archived (ADR 0035 G1).
    Archived,
    /// Every live record, archived or not.
    All,
    /// The recycle bin, archived records in it included.
    Deleted,
    /// Everything, for sync clients: deleted records are tombstones and
    /// archived ones carry `archived_at` (#287).
    Any,
}

impl RecordStatus {
    /// The condition on the records aliased `r` that keeps this status's
    /// rows, as SQL both stores share.
    pub(crate) fn condition(self) -> &'static str {
        match self {
            Self::Active => " AND r.deleted_at IS NULL AND r.archived_at IS NULL",
            Self::Archived => " AND r.deleted_at IS NULL AND r.archived_at IS NOT NULL",
            Self::All => " AND r.deleted_at IS NULL",
            Self::Deleted => " AND r.deleted_at IS NOT NULL",
            Self::Any => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordSort {
    #[default]
    Name,
    CreatedAt,
    UpdatedAt,
    /// The standard stamp that moves on every change (ADR 0014, #287).
    TouchedAt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    #[default]
    Asc,
    Desc,
}

/// An equality filter on an indexed field: a record matches when the field
/// holds any of `values`.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordFilter {
    pub field_id: Uuid,
    pub values: Vec<IndexValue>,
}

/// A keyset position: the sort value and id of the last record returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordCursor {
    pub sort_value: String,
    pub id: Uuid,
}

/// A resolved list request for one object.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RecordQuery {
    pub status: RecordStatus,
    pub sort: RecordSort,
    pub direction: SortDirection,
    pub limit: u16,
    pub after: Option<RecordCursor>,
    pub filters: Vec<RecordFilter>,
    pub owner: Option<Uuid>,
    /// A lowercase substring of the record name.
    pub name_contains: Option<String>,
    /// Sharing: only these rows are visible; `None` shows every row.
    pub visibility: Option<crate::Visibility>,
    /// Only records touched strictly after this moment (#287).
    pub touched_after: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordPage {
    pub records: Vec<Record>,
    pub next_cursor: Option<String>,
}

/// What a history entry records (ADR 0017).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryKind {
    Created,
    Changed,
    /// The record changed, but which fields and how was not recorded:
    /// history brought in from a source that kept only that it was updated,
    /// by whom and when (ADR 0035 §2). It names no field.
    Updated,
    Deleted,
    Undeleted,
    /// The record was archived (ADR 0035 G1): a lifecycle entry.
    Archived,
    /// The record came back from the archive.
    Unarchived,
}

impl HistoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Changed => "changed",
            Self::Updated => "updated",
            Self::Deleted => "deleted",
            Self::Undeleted => "undeleted",
            Self::Archived => "archived",
            Self::Unarchived => "unarchived",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "created" => Some(Self::Created),
            "changed" => Some(Self::Changed),
            "updated" => Some(Self::Updated),
            "deleted" => Some(Self::Deleted),
            "undeleted" => Some(Self::Undeleted),
            "archived" => Some(Self::Archived),
            "unarchived" => Some(Self::Unarchived),
            _ => None,
        }
    }
}

/// One tracked change to one record. `field` is `name`, `owner` or a field
/// API name for `Changed`, and absent otherwise.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub record_id: Uuid,
    pub object_id: Uuid,
    pub kind: HistoryKind,
    pub field: Option<String>,
    pub old_value: Option<Value>,
    pub new_value: Option<Value>,
    pub changed_at: DateTime<Utc>,
    pub changed_by: Option<Uuid>,
    pub correlation_id: Option<Uuid>,
    /// Where the change came from (#233); `None` for entries written
    /// before sources were recorded, or by an entry point that did not say.
    pub source: Option<crate::MutationSource>,
    /// The record's version the change made; `None` for entries written
    /// before versions were recorded (ADR 0055 §8).
    pub version: Option<i64>,
}

/// One page of a record's history, newest first.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub next_cursor: Option<String>,
}

/// What one write did to a record, in its activity (ADR 0017,
/// "Record activity").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Created,
    Updated,
    Archived,
    Unarchived,
    Deleted,
    Undeleted,
}

impl ActivityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Archived => "archived",
            Self::Unarchived => "unarchived",
            Self::Deleted => "deleted",
            Self::Undeleted => "undeleted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "created" => Some(Self::Created),
            "updated" => Some(Self::Updated),
            "archived" => Some(Self::Archived),
            "unarchived" => Some(Self::Unarchived),
            "deleted" => Some(Self::Deleted),
            "undeleted" => Some(Self::Undeleted),
            _ => None,
        }
    }

    /// The activity a history kind records: a field change is an update.
    pub fn of(kind: HistoryKind) -> Self {
        match kind {
            HistoryKind::Created => Self::Created,
            HistoryKind::Changed | HistoryKind::Updated => Self::Updated,
            HistoryKind::Archived => Self::Archived,
            HistoryKind::Unarchived => Self::Unarchived,
            HistoryKind::Deleted => Self::Deleted,
            HistoryKind::Undeleted => Self::Undeleted,
        }
    }
}

/// One write to one record: what it did, the version it left the record
/// at, and who made it, when and through what. It names no field and
/// holds no value, so whoever reads the record reads all of it. Every
/// write keeps one, whether or not the object or its fields track history.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordActivity {
    pub id: Uuid,
    pub record_id: Uuid,
    pub object_id: Uuid,
    pub kind: ActivityKind,
    /// The record's version after the write.
    pub version: i64,
    pub changed_at: DateTime<Utc>,
    pub changed_by: Option<Uuid>,
    pub correlation_id: Option<Uuid>,
    pub source: Option<crate::MutationSource>,
}

/// One page of a record's activity, newest version first.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityPage {
    pub entries: Vec<RecordActivity>,
    pub next_cursor: Option<String>,
}

/// What happened to a record, in the change log (ADR 0018).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Created,
    Updated,
    Deleted,
    Undeleted,
}

impl ChangeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Deleted => "deleted",
            Self::Undeleted => "undeleted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "created" => Some(Self::Created),
            "updated" => Some(Self::Updated),
            "deleted" => Some(Self::Deleted),
            "undeleted" => Some(Self::Undeleted),
            _ => None,
        }
    }
}

/// One entry of a workspace's change log: which record changed and which
/// fields, never their values. `position` is gap-free per workspace and in
/// commit order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordChange {
    pub position: i64,
    pub record_id: Uuid,
    pub object_id: Uuid,
    pub public_id: String,
    pub kind: ChangeKind,
    pub fields: Vec<String>,
    pub changed_at: DateTime<Utc>,
    pub changed_by: Option<Uuid>,
    pub correlation_id: Option<Uuid>,
}

/// The server version a replica record last took (ADR 0024 §3), and
/// whether the server had it in the recycle bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteVersion {
    pub version: i64,
    pub deleted: bool,
    /// The device's change-log position the local copy took the server's
    /// at: the member's changes after it are what the record still has to
    /// send.
    pub through: i64,
}

/// Where a replica's sync stands (ADR 0024 §3).
/// What a replica remembers for its offline lease (ADR 0024 §4): the limit
/// the server set and when the device last reached the server.
/// The workspace's members and roles as a replica last took them from the
/// server (ADR 0024, "Offline directory"): display names only, never
/// permissions, so a device can name the people and roles its records
/// mention while offline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplicaDirectory {
    pub members: std::collections::BTreeMap<uuid::Uuid, String>,
    pub roles: std::collections::BTreeMap<uuid::Uuid, String>,
}

/// A member's appearance in a workspace (ADR 0047 §8): a theme id, or
/// `None` for the workspace's default, and a mode (`system`, `light` or
/// `dark`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberAppearanceChoice {
    /// Required, though it may be null: a change names both.
    #[serde(deserialize_with = "required_theme")]
    pub theme: Option<String>,
    pub mode: String,
}

/// A field that must be present, even as `null`.
fn required_theme<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

/// The member's appearance a replica keeps: the workspace's copy as the
/// last sync took it, or a choice made on the device that is `pending`
/// until a sync sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaAppearance {
    pub choice: MemberAppearanceChoice,
    pub pending: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReplicaLease {
    pub offline_limit_seconds: Option<i64>,
    pub last_contact_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The latest device time the replica has seen, so turning the clock
    /// back cannot reopen a lease that has run out.
    pub clock_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    /// The trusted clock's reading at the last contact, when the app has
    /// one (ADR 0024, "Trusted elapsed time").
    pub contact_trusted: Option<crate::TrustedInstant>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyncPositions {
    /// The device's own change log is pushed up to here: every entry at or
    /// before it has nothing left to send.
    pub pushed: i64,
    /// The server's change log position the replica has pulled to, and
    /// the workspace metadata version it last applied. `None` before the
    /// first pull.
    pub pulled: Option<i64>,
    pub metadata_version: Option<i64>,
}

/// What a replica's definitions were last taken under (ADR 0024, "Access
/// that changes without a definition"). `None` before the first taking, and
/// on a device that took its definitions before it kept these.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefinitionsAccess {
    /// The access version the server sent with them, as it sent it: the
    /// device only ever compares it with the next one. `None` too when the
    /// server sends none.
    pub server: Option<String>,
    /// The access version of the replica's own caller then
    /// ([`crate::ObjectCaller::access_version`]): the object permissions
    /// the definitions grant are granted to that caller's roles.
    pub caller: Option<String>,
}

/// One page of the change log, visible to the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct ChangePage {
    /// Changes the caller can see, oldest first, with the object API name.
    pub changes: Vec<(String, RecordChange)>,
    /// Resume after this position; it advances past changes the caller
    /// cannot see, so a page can be empty while the log moves on.
    pub next_after: i64,
    /// The newest position in the workspace's log.
    pub head: i64,
    /// The workspace metadata version when the page was read (ADR 0024 §3).
    /// When it moves, a synced device fetches definitions again before it
    /// applies the page's records.
    pub metadata_version: i64,
    /// How many recycle-bin purge passes have removed records (ADR 0035
    /// G2). When it moves, a synced device asks which of the records it
    /// holds are gone, since a purged record leaves no change behind.
    pub purges: i64,
}

/// A validation rule (ADR 0021): when its condition is true, a save is
/// blocked with its message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationRule {
    pub id: Uuid,
    pub object_id: Uuid,
    /// Unique per object: `[a-z][a-z0-9_]*`.
    pub name: String,
    pub description: Option<String>,
    /// A boolean formula describing the error.
    pub condition: String,
    pub message: String,
    /// The field the message is shown on; `None` shows it on the record.
    pub error_field: Option<String>,
    pub active: bool,
    /// The plugin that declared the rule (`[[objects.validation_rules]]`),
    /// which keeps it in line with its manifest. Administrators may turn
    /// such a rule off and on, and change nothing else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_plugin: Option<String>,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateValidationRule {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub condition: String,
    pub message: String,
    #[serde(default)]
    pub error_field: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateValidationRule {
    pub expected_version: i64,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub condition: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub error_field: Option<Option<String>>,
    #[serde(default)]
    pub active: Option<bool>,
}

/// What a quick action does (ADR 0032 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuickActionKind {
    /// A short form of chosen fields of the record, with preset values.
    Update,
    /// A form for a child record pointing at this one.
    Create,
}

impl QuickActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Update => "update",
            Self::Create => "create",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "update" => Some(Self::Update),
            "create" => Some(Self::Create),
            _ => None,
        }
    }
}

/// An administrator-defined quick action on an object (ADR 0032): a
/// shortcut to the normal create and update APIs that grants nothing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuickAction {
    pub id: Uuid,
    pub object_id: Uuid,
    /// Unique per object: `[a-z][a-z0-9_]*`.
    pub name: String,
    pub label: String,
    pub kind: QuickActionKind,
    /// Display order; ties are ordered by name.
    pub position: i32,
    /// The child object a create action makes a record of.
    #[serde(skip)]
    pub target_object_id: Option<Uuid>,
    /// API name of the child object, resolved for callers.
    pub target_object: Option<String>,
    /// The lookup or master-detail field on the child object that points
    /// at this object and is set to the current record.
    pub target_field: Option<String>,
    /// API names of the fields the form asks for, in order: of this object
    /// for an update action, of the child object for a create action.
    pub fields: Vec<String>,
    /// Constant values applied on save, by field API name.
    pub presets: BTreeMap<String, Value>,
    /// When an update action is offered on a record: only while one of the
    /// object's picklists holds one of some values, such as a status
    /// before the one the action sets. `None` offers it on every record.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offered_when: Option<OfferedWhen>,
    /// The message the action prepares for the member to send from their
    /// own phone once it has run (ADR 0041 §9).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<crate::action_messages::ActionMessage>,
    /// The plugin that declared the action (`[[objects.quick_actions]]`),
    /// which keeps it in line with its manifest; administrators cannot
    /// change or delete it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_plugin: Option<String>,
    /// The action always asks for a second press before it runs, whatever
    /// fields it asks for. Only a plugin's declaration sets it.
    #[serde(default)]
    pub confirm: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
}

/// When an update quick action is offered on a record: while the picklist
/// `field` (an API name of the action's object) holds one of `values`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedWhen {
    pub field: String,
    pub values: Vec<String>,
}

impl OfferedWhen {
    /// Whether a record whose `field` holds `value` meets the condition.
    pub fn holds(&self, value: Option<&Value>) -> bool {
        value
            .and_then(Value::as_str)
            .is_some_and(|value| self.values.iter().any(|wanted| wanted == value))
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateQuickAction {
    pub name: String,
    pub label: String,
    pub kind: QuickActionKind,
    /// Defaults to after the object's existing actions.
    #[serde(default)]
    pub position: Option<i32>,
    /// API name of the child object, for a create action.
    #[serde(default)]
    pub target_object: Option<String>,
    #[serde(default)]
    pub target_field: Option<String>,
    pub fields: Vec<String>,
    #[serde(default)]
    pub presets: BTreeMap<String, Value>,
    /// For an update action: offered only while a picklist holds one of
    /// some values.
    #[serde(default)]
    pub offered_when: Option<OfferedWhen>,
}

/// A create quick action a plugin declares on one of its objects for every
/// object entering a related-to field's allowlist (ADR 0033 §3): the
/// template the engine creates ordinary quick actions from. It is kept per
/// workspace with the objects the action was already offered to, so the
/// engine creates an action only when an object enters the allowlist and
/// never again while it stays there, even if an administrator deleted it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RelatedAction {
    pub id: Uuid,
    /// The plugin object whose records the action makes.
    pub object_id: Uuid,
    /// Its related-to field, set to the current record.
    pub field_id: Uuid,
    pub owner_plugin: String,
    pub name: String,
    pub label: String,
    pub fields: Vec<String>,
    pub presets: BTreeMap<String, Value>,
    /// Objects in the allowlist that were offered the action since they
    /// last entered it, in the order they were.
    pub offered_to: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// How a plugin object's records appear on the Activity timeline of the
/// records they point at (ADR 0033 §4), kept per workspace from the
/// plugin's manifest (`[objects.timeline]`). Fields are held by id, so a
/// source follows its fields whatever happens to their labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TimelineSource {
    /// The plugin object whose records are listed.
    pub object_id: Uuid,
    pub owner_plugin: String,
    /// Its lookup or related-to fields that may point at the viewed record,
    /// in the declaration's order.
    pub through: Vec<Uuid>,
    /// Its date or date-time field ordering the timeline.
    pub date_field_id: Uuid,
    /// When a record is open; `None` lists every record as past.
    pub open: Option<TimelineOpen>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// When a timeline record counts as open (ADR 0033 §4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimelineOpen {
    /// While a picklist has a value.
    FieldEquals { field_id: Uuid, value: String },
    /// While the timeline date is today or later, in UTC.
    Upcoming,
}

/// A partial change to a quick action. Its kind and target are fixed.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateQuickAction {
    pub expected_version: i64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub position: Option<i32>,
    #[serde(default)]
    pub fields: Option<Vec<String>>,
    #[serde(default)]
    pub presets: Option<BTreeMap<String, Value>>,
    /// `null` offers the action on every record again.
    #[serde(default, deserialize_with = "crate::model::present")]
    pub offered_when: Option<Option<OfferedWhen>>,
}

/// The values a member sends to run an update quick action on a record
/// (ADR 0032): the record version they read and the fields the action's
/// form asks for. Its presets are applied by the engine.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunQuickAction {
    pub expected_version: i64,
    #[serde(default)]
    pub values: serde_json::Map<String, Value>,
}

/// When a record-triggered automation runs (ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationTrigger {
    Create,
    Update,
    CreateOrUpdate,
    /// A record moved to the recycle bin; after saving only.
    Delete,
    /// A record restored from the recycle bin; after saving only.
    Undelete,
}

/// What happened to the record an automation runs for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveEvent {
    Create,
    /// Field changes and owner changes.
    Update,
    Delete,
    Undelete,
}

impl SaveEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
            Self::Undelete => "undelete",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "create" => Some(Self::Create),
            "update" => Some(Self::Update),
            "delete" => Some(Self::Delete),
            "undelete" => Some(Self::Undelete),
            _ => None,
        }
    }
}

impl AutomationTrigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::CreateOrUpdate => "create_or_update",
            Self::Delete => "delete",
            Self::Undelete => "undelete",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "create" => Some(Self::Create),
            "update" => Some(Self::Update),
            "create_or_update" => Some(Self::CreateOrUpdate),
            "delete" => Some(Self::Delete),
            "undelete" => Some(Self::Undelete),
            _ => None,
        }
    }

    /// Whether an event fires it.
    pub fn fires(self, event: SaveEvent) -> bool {
        matches!(
            (self, event),
            (Self::Create | Self::CreateOrUpdate, SaveEvent::Create)
                | (Self::Update | Self::CreateOrUpdate, SaveEvent::Update)
                | (Self::Delete, SaveEvent::Delete)
                | (Self::Undelete, SaveEvent::Undelete)
        )
    }
}

/// Whether an automation changes the record before it is written or acts
/// on other records after it is written (ADR 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationTiming {
    BeforeSave,
    AfterSave,
    /// After the change commits, in the background, with retries
    /// (ADR 0022 §6).
    Async,
    /// At a time set by `schedule`, in the background, with retries.
    Scheduled,
}

impl AutomationTiming {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BeforeSave => "before_save",
            Self::AfterSave => "after_save",
            Self::Async => "async",
            Self::Scheduled => "scheduled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "before_save" => Some(Self::BeforeSave),
            "after_save" => Some(Self::AfterSave),
            "async" => Some(Self::Async),
            "scheduled" => Some(Self::Scheduled),
            _ => None,
        }
    }

    /// Whether it runs in the background, from a queued job.
    pub fn is_background(self) -> bool {
        matches!(self, Self::Async | Self::Scheduled)
    }
}

/// When a scheduled automation runs: `offset_minutes` after (or, when
/// negative, before) the value of the date or date-time field `from`, or
/// after the change when `from` is `None` (ADR 0022 §6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    pub offset_minutes: i64,
    #[serde(default)]
    pub from: Option<String>,
}

/// Sets a field to the value of a formula evaluated on the record that
/// triggered the automation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    /// `name` or a field API name on the record being written.
    pub field: String,
    pub formula: String,
}

/// The most related records a `compose_text` action reads (ADR 0045 E10).
pub const COMPOSE_RECORDS_MAX: usize = 10;

/// What an automation does (ADR 0022).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutomationAction {
    /// Sets fields on the record being saved (before save), or on the
    /// record a background automation ran for.
    UpdateRecord {
        /// Runs the action only when this boolean formula holds (ADR 0022 §7).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<String>,
        values: Vec<Assignment>,
    },
    /// After save: updates the record a lookup on the saved record points to.
    UpdateRelated {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<String>,
        lookup: String,
        /// After-save automations only (ADR 0045 E8): updates the record the
        /// lookup pointed to before the change, when the change moved it to
        /// another record or cleared it. Nothing happens on a create, or
        /// when the lookup did not change.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        previous: bool,
        values: Vec<Assignment>,
    },
    /// After save: creates a record of an object.
    CreateRecord {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<String>,
        object: String,
        values: Vec<Assignment>,
    },
    /// Sets a text field from two fields of related records (ADR 0045 E10):
    /// the records of `related_object` whose `related_lookup` points at the
    /// record being set and that meet `filter`, in `order_by` order, at most
    /// [`COMPOSE_RECORDS_MAX`]. Records sharing the `shared` value are
    /// grouped: "Ana & João Silva", "Ana Silva & João Costa". It reads them
    /// as the system, and sets the field only while the boolean field
    /// `only_while` on that record is on and some record has a value.
    ComposeText {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<String>,
        /// The record to set: the record a lookup on the saved record points
        /// to, after saving, or the record itself when absent (before
        /// saving, or the record a background automation ran for).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lookup: Option<String>,
        /// As on `update_related` (ADR 0045 E8).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        previous: bool,
        /// `name` or a text field on the record being set.
        field: String,
        /// A boolean field on the record being set.
        only_while: String,
        related_object: String,
        /// A lookup on `related_object` to the record being set's object.
        related_lookup: String,
        /// One condition of the query language (ADR 0019), as after WHERE.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<String>,
        /// A field of `related_object` the records are taken in, ascending.
        order_by: String,
        /// The text each record contributes, which may follow a lookup
        /// (`contacts:contact.contacts:first_name`).
        first: String,
        /// The text records are grouped by, which may follow a lookup.
        shared: String,
    },
    /// After save: publishes a workspace-defined platform event whose fields
    /// are the values of formulas (ADR 0022 §7).
    PublishEvent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        when: Option<String>,
        /// `[a-z][a-z0-9_]*`, at most 63 characters.
        event: String,
        /// Each `field` names a field of the event.
        values: Vec<Assignment>,
    },
}

impl AutomationAction {
    pub fn values(&self) -> &[Assignment] {
        match self {
            Self::UpdateRecord { values, .. }
            | Self::UpdateRelated { values, .. }
            | Self::CreateRecord { values, .. }
            | Self::PublishEvent { values, .. } => values,
            Self::ComposeText { .. } => &[],
        }
    }

    /// Whether it sets fields on the record the automation runs for, which
    /// only happens before saving or in the background.
    pub fn updates_own_record(&self) -> bool {
        matches!(
            self,
            Self::UpdateRecord { .. } | Self::ComposeText { lookup: None, .. }
        )
    }

    pub fn when(&self) -> Option<&str> {
        match self {
            Self::UpdateRecord { when, .. }
            | Self::UpdateRelated { when, .. }
            | Self::CreateRecord { when, .. }
            | Self::PublishEvent { when, .. }
            | Self::ComposeText { when, .. } => when.as_deref(),
        }
    }
}

/// A record-triggered automation (ADR 0022).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Automation {
    pub id: Uuid,
    pub object_id: Uuid,
    /// Unique per object: `[a-z][a-z0-9_]*`. Automations run in name order.
    pub name: String,
    pub description: Option<String>,
    pub trigger: AutomationTrigger,
    pub timing: AutomationTiming,
    /// A boolean formula; the automation runs only when it is true. `None`
    /// runs it on every save its trigger covers.
    pub condition: Option<String>,
    pub actions: Vec<AutomationAction>,
    /// Scheduled automations only.
    pub schedule: Option<Schedule>,
    pub active: bool,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<Uuid>,
    pub updated_at: DateTime<Utc>,
    pub updated_by: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateAutomation {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub trigger: AutomationTrigger,
    pub timing: AutomationTiming,
    #[serde(default)]
    pub condition: Option<String>,
    pub actions: Vec<AutomationAction>,
    #[serde(default)]
    pub schedule: Option<Schedule>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAutomation {
    pub expected_version: i64,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub trigger: Option<AutomationTrigger>,
    #[serde(default, deserialize_with = "crate::model::present")]
    pub condition: Option<Option<String>>,
    #[serde(default)]
    pub actions: Option<Vec<AutomationAction>>,
    #[serde(default)]
    pub schedule: Option<Schedule>,
    #[serde(default)]
    pub active: Option<bool>,
}

/// Whether an automation run finished its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Succeeded,
    /// The change it ran for was rolled back.
    Failed,
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// One time an automation's condition held and it acted (ADR 0022 §5).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutomationRun {
    pub id: Uuid,
    pub automation_id: Uuid,
    pub object_id: Uuid,
    /// The public ID of the record it ran for.
    pub record: String,
    pub event: SaveEvent,
    pub outcome: RunOutcome,
    /// Why it failed; administrator-facing, no record values.
    pub detail: Option<String>,
    /// Records its actions saved.
    pub saves: i64,
    pub ran_at: DateTime<Utc>,
    pub ran_by: Option<Uuid>,
    pub correlation_id: Option<Uuid>,
}

/// Where a queued automation job is (ADR 0022 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Waiting until `due_at`, or for a retry.
    Pending,
    /// Claimed by a worker until `locked_until`.
    Running,
    Succeeded,
    /// Out of attempts; an administrator can retry it.
    Failed,
    /// Cancelled by an administrator, or no longer needed.
    Cancelled,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// A background or scheduled automation run, queued with the change that
/// fired it (ADR 0022 §6).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AutomationJob {
    pub id: Uuid,
    pub automation_id: Uuid,
    pub object_id: Uuid,
    pub record_id: Uuid,
    /// The record's public ID.
    pub record: String,
    pub event: SaveEvent,
    /// Scheduled jobs: one pending job per automation and record.
    pub scheduled: bool,
    pub due_at: DateTime<Utc>,
    pub status: JobStatus,
    pub attempts: i32,
    pub locked_until: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    /// How many queued jobs led to this one, against endless chains.
    pub depth: i32,
    /// The member whose change queued it; its changes are theirs.
    pub actor_id: Uuid,
    pub correlation_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// What a bulk job does to each row (ADR 0023 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkOperation {
    Insert,
    Update,
    Delete,
}

impl BulkOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Insert => "insert",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "insert" => Some(Self::Insert),
            "update" => Some(Self::Update),
            "delete" => Some(Self::Delete),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkStatus {
    /// Waiting for the worker, or between batches.
    Queued,
    /// A worker holds it until `locked_until`.
    Running,
    /// Every row was processed.
    Completed,
    /// Stopped by its submitter or an administrator; unprocessed rows stay
    /// pending.
    Aborted,
}

impl BulkStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Aborted => "aborted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "aborted" => Some(Self::Aborted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkRowStatus {
    Pending,
    Succeeded,
    Failed,
}

impl BulkRowStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// A bulk job (ADR 0023 §2): rows applied in the background, each as a
/// change of its own, with the submitting member's access.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BulkJob {
    pub id: Uuid,
    /// The object's API name.
    pub object: String,
    pub operation: BulkOperation,
    pub status: BulkStatus,
    pub total: i64,
    pub succeeded: i64,
    pub failed: i64,
    /// The member who submitted it. Rows run with their access as it is
    /// when each batch runs.
    pub actor_id: Uuid,
    pub correlation_id: Uuid,
    pub locked_until: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// One row of a bulk job and what became of it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BulkRow {
    pub job_id: Uuid,
    /// Its position in the submitted rows, from 0.
    pub index: i32,
    pub input: Value,
    pub status: BulkRowStatus,
    /// The record it created or changed.
    pub record: Option<String>,
    /// The problem, as the single-record route would report it.
    pub errors: Option<Value>,
}

#[cfg(test)]
mod name_auto_tests {
    use super::NameAuto;

    #[test]
    fn numbered_names_pad_and_grow() {
        let auto = NameAuto {
            prefix: "PC-".into(),
            digits: 3,
        };
        assert_eq!(auto.name(7), "PC-007");
        assert_eq!(auto.name(1234), "PC-1234");
        assert_eq!(auto.provisional(7), "PC-~007");
        assert_eq!(auto.number("PC-007"), Some(7));
        assert_eq!(auto.number("PC-1234"), Some(1234));
        // A provisional name, another prefix and free text carry no number.
        assert_eq!(auto.number("PC-~007"), None);
        assert_eq!(auto.number("V-007"), None);
        assert_eq!(auto.number("PC-"), None);
        assert_eq!(auto.number("PC-7a"), None);
        assert_eq!(auto.number("PC-99999999999999999999999"), None);
    }
}
