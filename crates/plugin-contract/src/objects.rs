//! Engine objects a plugin declares (ADR 0033 §2, ADR 0015 §3).
//!
//! `[[objects]]` in `plugin.toml` describes object and field definitions in
//! the plugin's own namespace, shaped after the object engine's inputs. The
//! declaration is inert data: the kernel creates or migrates the objects in
//! a workspace through the object engine when the plugin is enabled there,
//! with `origin = plugin` and the plugin as owner. Nothing here touches
//! storage.
//!
//! The API name of every declared object and field is `<plugin id>:<name>`;
//! the plugin id is the namespace. A reference (lookup or related-to) names
//! its target by API name: one of the plugin's own objects, or an object of
//! a plugin it declares a dependency on. A plugin cannot target `custom`
//! objects, which only exist in some workspaces.
//!
//! A related-to field may start with an empty or partial allowlist: the
//! workspace's administrators choose its targets once it is installed
//! (ADR 0033 §2). An object may also declare *related actions*
//! (`[[objects.related_actions]]`): a create quick action (ADR 0032) the
//! engine adds to every object that enters one of its related-to fields'
//! allowlists, making a record of this object with that field set to the
//! current record.
//!
//! An object may also declare how its records appear on the *Activity
//! timeline* of the records they point at (`[objects.timeline]`, ADR 0033
//! §4): through which of its lookup or related-to fields, ordered by which
//! date, and when a record counts as open. The kernel knows nothing of what
//! the records are; it serves every declared source the same way.
//!
//! An object may declare *quick actions* (`[[objects.quick_actions]]`, ADR
//! 0032): update actions that set some of its fields, each offered only
//! while one of its picklists holds some values, and each may prepare a
//! *message* for the member to send from their own phone
//! (`[objects.quick_actions.message]`, ADR 0041 §9; see [`crate::messages`]).
//! And it may declare
//! *validation rules* (`[[objects.validation_rules]]`, ADR 0021): formulas
//! that block a save, which may count the records of the plugin's other
//! objects that point at the record (`RELATEDCOUNT`). The kernel keeps
//! both in line with the manifest, as the plugin's own: administrators may
//! turn a rule off, and change nothing else.
//!
//! An object may declare *starting automations* (`[[objects.automations]]`,
//! ADR 0037 §6): values the engine sets on the record being saved, before
//! it is saved, from formulas over the record. The kernel adds them as
//! ordinary workspace automations (ADR 0022) when it creates the object, so
//! administrators may change, turn off or delete them; it never adds them
//! again or changes them afterwards.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Objects per plugin.
pub const MAX_PLUGIN_OBJECTS: usize = 20;
/// Fields per declared object. Workspace administrators may add their own
/// `custom` fields on top, up to the engine's limit per object.
pub const MAX_PLUGIN_OBJECT_FIELDS: usize = 100;
/// The longest email address a plugin's email field may allow (ADR 0035
/// G8); without `max_length` it allows 255.
pub const MAX_PLUGIN_EMAIL_LENGTH: i32 = 320;
/// Picklist options per field.
pub const MAX_PLUGIN_FIELD_OPTIONS: usize = 200;
/// Objects a related-to field may allow, as in the engine. A plugin's
/// related-to field may start with fewer, none included.
pub const MAX_PLUGIN_REFERENCE_OBJECTS: usize = 10;
/// Related actions per declared object: an object an allowlist names has at
/// most 10 quick actions anyway (ADR 0032 §2).
pub const MAX_PLUGIN_RELATED_ACTIONS: usize = 10;
/// Starting automations per declared object.
pub const MAX_PLUGIN_AUTOMATIONS: usize = 10;
/// Quick actions per declared object, as the engine allows (ADR 0032 §2).
pub const MAX_PLUGIN_QUICK_ACTIONS: usize = 10;
/// Validation rules per declared object.
pub const MAX_PLUGIN_VALIDATION_RULES: usize = 20;
/// Characters in a validation rule's condition.
pub const MAX_PLUGIN_RULE_CONDITION: usize = 3_900;
/// Characters in a validation rule's message, as in the engine.
pub const MAX_PLUGIN_RULE_MESSAGE: usize = 255;
/// Values an action's `offered_when` names.
pub const MAX_OFFERED_WHEN_VALUES: usize = 50;
/// Values one starting automation sets.
pub const MAX_PLUGIN_AUTOMATION_VALUES: usize = 20;
/// Characters in one of a starting automation's formulas.
pub const MAX_PLUGIN_AUTOMATION_FORMULA: usize = 2_000;
/// Fields a related action's form asks for, and presets it applies, as for
/// quick actions.
pub const MAX_RELATED_ACTION_FIELDS: usize = 20;
pub const MAX_RELATED_ACTION_PRESETS: usize = 20;
/// The engine's limits on text lengths and decimal places.
pub const MAX_PLUGIN_TEXT_LENGTH: i32 = 255;
pub const MAX_PLUGIN_LONG_TEXT_LENGTH: i32 = 131_072;
pub const MAX_PLUGIN_FIELD_SCALE: i32 = 8;
/// Characters in a device pin's filter, and related sets it keeps.
pub const MAX_DEVICE_PIN_FILTER: usize = 2_000;
pub const MAX_DEVICE_PIN_RELATED: usize = 5;
const MAX_LABEL_CHARS: usize = 80;
const MAX_DESCRIPTION_CHARS: usize = 1000;
const MAX_NAME_BYTES: usize = 63;

/// One object a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ObjectDecl {
    /// Short name; the API name is `<plugin id>:<name>`.
    pub name: String,
    pub label: String,
    pub plural_label: String,
    #[serde(default)]
    pub description: Option<String>,
    /// Label of the standard name field; "Name" when left out.
    #[serde(default)]
    pub name_label: Option<String>,
    /// Three characters, a lowercase letter first, then lowercase letters
    /// or digits (ADR 0015 §3). Fixed once installed: public ids carry it.
    pub key_prefix: String,
    /// The sharing model the object starts with in each workspace. The
    /// workspace owns it afterwards; upgrades never change it.
    #[serde(default)]
    pub sharing_model: Option<ObjectSharingDecl>,
    #[serde(default)]
    pub searchable: Option<bool>,
    #[serde(default)]
    pub track_history: Option<bool>,
    #[serde(default)]
    pub in_navigation: Option<bool>,
    #[serde(default)]
    pub fields: Vec<ObjectFieldDecl>,
    /// Create quick actions this object offers to the objects its related-to
    /// fields allow.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related_actions: Vec<RelatedActionDecl>,
    /// How this object's records appear on the Activity timeline of the
    /// records they point at (ADR 0033 §4). At most one per object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<TimelineDecl>,
    /// Short name of the single-value picklist the record page shows as a
    /// path and the board groups by (ADR 0037 §2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_field: Option<String>,
    /// Short name of the date or date-time field that says when a record is
    /// scheduled (ADR 0041 §4): lists offer Reschedule for it, and the
    /// calendar places entries by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar_start: Option<String>,
    /// Short name of the field, of the start's type, where a scheduled
    /// record ends. Rescheduling moves it by as much as the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar_end: Option<String>,
    /// The fields the record name is composed from (ADR 0035 G17): the
    /// engine then writes every record's name itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_from: Option<NameFromDecl>,
    /// Numbered record names (ADR 0045 E4): the engine names each record
    /// with `prefix` and the object's next number. Not with `name_from`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_auto: Option<NameAutoDecl>,
    /// Installed out of service: the object stays suspended when the plugin
    /// is enabled, until the plugin wakes it (ADR 0035 G11). Waking is for
    /// good; a later manifest cannot make an awake object dormant again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dormant: bool,
    /// The record resource this object serves (ADR 0035 G6), such as
    /// `platform.contacts.person`: other plugins' ADR 0012
    /// `[[extensions.fields]]` for that resource become fields of this
    /// object. Always in the plugin's own namespace, and at most one object
    /// per resource.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource: Option<String>,
    /// Automations the engine adds when it creates the object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub automations: Vec<ObjectAutomationDecl>,
    /// Update quick actions the plugin keeps on the object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quick_actions: Vec<QuickActionDecl>,
    /// Validation rules the plugin keeps on the object.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub validation_rules: Vec<ValidationRuleDecl>,
    /// The records a synced device always keeps in full (ADR 0041 §8,
    /// "Always on the device"). The engine checks it when the plugin is
    /// installed: its cap, and that its filter bounds the records it keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_pin: Option<DevicePinDecl>,
}

/// An update quick action (ADR 0032) on the declaring object: a short form
/// of `fields` with `presets` applied on save, offered on a record only
/// while `offered_when` holds. Fields are the object's own, by short name;
/// `name` is the record name.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QuickActionDecl {
    /// Unique per object: `[a-z][a-z0-9_]*`.
    pub name: String,
    pub label: String,
    /// The fields the form asks for, possibly none.
    #[serde(default)]
    pub fields: Vec<String>,
    /// Constant values applied on save, by short field name.
    #[serde(default)]
    pub presets: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offered_when: Option<OfferedWhenDecl>,
    /// The action always asks for a second press before it runs, whatever
    /// fields it asks for: for a step that cannot be taken back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub confirm: bool,
    /// The message the action prepares for the member to send from their
    /// own phone once it has run (ADR 0041 §9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<crate::messages::ActionMessageDecl>,
    /// Running the action starts a journey: the member travels to the
    /// record, for as long as it holds what the action set. A phone may
    /// then show the way there (ADR 0041 §10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journey: Option<JourneyDecl>,
}

/// Where a quick action's journey leads, and what takes it back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct JourneyDecl {
    /// Short name of the object's address field the member travels to. While
    /// it is empty, the card's `address_fallback` stands in for it.
    pub address: String,
    /// The object's quick action that takes the journey back, offered beside
    /// the way while the member may run it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<String>,
}

/// While one of the object's single-value picklists holds one of `values`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OfferedWhenDecl {
    /// Short name of the picklist.
    pub field: String,
    pub values: Vec<String>,
}

/// A validation rule (ADR 0021) on the declaring object: when `condition`
/// is true, the save is refused with `message`. Formulas name fields by API
/// name (`<plugin id>:<field>`) and are checked by the engine when the rule
/// is installed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ValidationRuleDecl {
    /// Unique per object: `[a-z][a-z0-9_]*`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub condition: String,
    pub message: String,
    /// Short name of the field the message is shown on; on the record
    /// without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_field: Option<String>,
}

/// A device pin (ADR 0041 §8): the records matching `filter`, read as the
/// member, that a synced device always keeps in full, with the records
/// their `lookups` point at and the `children` that point at them. A pin
/// decides only where a record is kept, never whether the member may have
/// it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DevicePinDecl {
    /// A condition in the query language (ADR 0019), as a `WHERE` clause
    /// on the object, naming fields by API name. It must bound one of the
    /// object's indexed date or date-time fields from below and above.
    pub filter: String,
    /// The most records the pin keeps, and the most each related set
    /// keeps; 500 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<u32>,
    /// Short names of the object's lookup fields whose records are kept
    /// with each pinned record.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lookups: Vec<String>,
    /// Records of other objects of the plugin that point at a pinned
    /// record through a lookup, kept with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<DevicePinChildDecl>,
}

/// Records of `object` whose lookup `field` points at a pinned record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DevicePinChildDecl {
    /// Short name of one of the plugin's objects.
    pub object: String,
    /// Short name of its lookup field to the pinned object.
    pub field: String,
}

/// A starting automation (ADR 0037 §6): before a record is saved, and when
/// `condition` holds, set each of `set`'s fields to its formula's value.
/// Formulas name fields by API name (`<plugin id>:<field>`) and are checked
/// by the engine when the automation is added.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ObjectAutomationDecl {
    /// Unique per object: `[a-z][a-z0-9_]*`.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub trigger: ObjectAutomationTrigger,
    /// A boolean formula. Without one, the automation runs on every save
    /// its trigger covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    pub set: Vec<ObjectAutomationValue>,
}

/// A record name composed from two or three of the object's own text
/// fields, joined by `separator` (ADR 0035 G17).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NameFromDecl {
    /// Short names of the object's text fields, in order.
    pub fields: Vec<String>,
    #[serde(default = "NameFromDecl::default_separator")]
    pub separator: String,
}

impl NameFromDecl {
    fn default_separator() -> String {
        " ".to_owned()
    }
}

/// Record names the engine numbers (ADR 0045 E4): `prefix`, then the
/// object's next number padded with zeros to `digits`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NameAutoDecl {
    #[serde(default)]
    pub prefix: String,
    pub digits: u8,
}

/// Characters in an auto-numbered name's prefix.
pub const MAX_NAME_AUTO_PREFIX: usize = 10;
/// The most digits an auto-numbered name is padded to.
pub const MAX_NAME_AUTO_DIGITS: u8 = 10;

/// Characters in a composed name's separator.
pub const MAX_NAME_SEPARATOR: usize = 5;

/// The saves a starting automation runs on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ObjectAutomationTrigger {
    Create,
    Update,
    CreateOrUpdate,
}

/// One value a starting automation sets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ObjectAutomationValue {
    /// Short name of one of the object's own stored fields.
    pub field: String,
    pub formula: String,
}

/// Fields a timeline declaration reaches the viewed record through.
pub const MAX_TIMELINE_THROUGH: usize = 5;

/// A timeline source (ADR 0033 §4): this object's records are listed on the
/// timeline of every record one of the `through` fields points at.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TimelineDecl {
    /// Short names of 1 to 5 of the object's lookup or related-to fields,
    /// in order of preference: an item names the first that matched.
    pub through: Vec<String>,
    /// Short name of the object's date or date-time field that orders the
    /// timeline. It must be indexed, as the timeline filters and sorts on it.
    pub date: String,
    /// When a record is open: listed under "Open and upcoming" rather than
    /// "Past". Without it, every record is past.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<TimelineOpenDecl>,
}

/// When a timeline record counts as open.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum TimelineOpenDecl {
    /// While one of the object's picklists has a value, such as a task's
    /// status being `open`. The picklist must be indexed.
    Field { field: String, equals: String },
    /// `"upcoming"`: while the timeline date is today or later (UTC).
    Keyword(TimelineOpenKeyword),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimelineOpenKeyword {
    Upcoming,
}

/// A create quick action (ADR 0032) that every object entering the
/// allowlist of `field` receives: it makes a record of the declaring object
/// with `field` set to the current record. Once created it is an ordinary
/// workspace action that administrators may edit or delete; the engine
/// creates it only when an object enters the allowlist.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RelatedActionDecl {
    /// Short name of one of the object's related-to fields.
    pub field: String,
    /// The quick action's name on each object it is added to.
    pub name: String,
    pub label: String,
    /// The fields the form asks for, by API name: `name` or
    /// `<plugin id>:<field>`.
    pub fields: Vec<String>,
    /// Constant values applied on save, by field API name.
    #[serde(default)]
    pub presets: BTreeMap<String, Value>,
}

/// The organisation-wide default for an object's records.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ObjectSharingDecl {
    Private,
    Read,
    ReadWrite,
}

impl ObjectSharingDecl {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Read => "read",
            Self::ReadWrite => "read_write",
        }
    }
}

/// One field of a declared object.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ObjectFieldDecl {
    /// Short name; the API name is `<plugin id>:<name>`.
    pub name: String,
    pub label: String,
    pub field_type: ObjectFieldType,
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
    /// Picklist and multi-select picklist values.
    #[serde(default)]
    pub options: Vec<ObjectFieldOption>,
    /// A lookup's target, by API name.
    #[serde(default)]
    pub reference_object: Option<String>,
    /// A related-to field's allowlist, by API name.
    #[serde(default)]
    pub reference_objects: Vec<String>,
    /// A lookup's delete behaviour; `clear` when left out.
    #[serde(default)]
    pub delete_behaviour: Option<ObjectDeleteBehaviour>,
    /// A lookup to its own object that forms a hierarchy, such as a parent
    /// account: writes that would make a cycle, or a chain deeper than 10
    /// levels, are refused (ADR 0045 E3). Left out when false, so
    /// manifests stored before it read and hash the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hierarchy: bool,
    /// Forms and record pages show the field only for some values of a
    /// picklist of the same object, declared before it (ADR 0045 E5).
    /// Presentation only: it hides nothing from the API. Left out when
    /// unset, so manifests stored before it read and hash the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_for: Option<ObjectShownForDecl>,
    /// Workspaces may add their own values to the picklist beside the
    /// plugin's, and deactivate the plugin's (ADR 0045 E7). Left out when
    /// unset, so manifests stored before it read and hash the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extensible: bool,
    /// The permission a member needs to read the field's values (G5 of
    /// ADR 0035); one this plugin declares.
    #[serde(default)]
    pub read_permission: Option<String>,
    /// The permission a member needs, on top of reading, to change the
    /// field's values; one this plugin declares.
    #[serde(default)]
    pub write_permission: Option<String>,
    /// How sensitive the values are (ADR 0035 G9): `public`, `internal`,
    /// `personal` or `sensitive`; unclassified when left out.
    #[serde(default)]
    pub data_classification: Option<ObjectDataClassification>,
    /// Why the values are processed; required unless the field is
    /// unclassified or public.
    #[serde(default)]
    pub purpose: Option<String>,
    /// How many days the values are meant to be kept.
    #[serde(default)]
    pub retention_days: Option<i32>,
    /// Whether the values are declared as stored encrypted; required for
    /// sensitive fields.
    #[serde(default)]
    pub encrypted: bool,
}

/// How sensitive a declared field's values are (ADR 0035 G9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectDataClassification {
    Public,
    Internal,
    Personal,
    Sensitive,
}

/// The longest purpose a declared field may state.
pub const MAX_PURPOSE_CHARS: usize = 4000;

/// The engine field types a plugin may declare. Formula, master-detail and
/// roll-up summary fields are left out for now: they tie objects together
/// in ways an upgrade could not migrate safely.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ObjectFieldType {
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
    RelatedTo,
    /// Free-form tags (ADR 0035 G7).
    TextList,
    /// A postal address with optional coordinates (ADR 0041).
    Address,
}

impl ObjectFieldType {
    /// The engine's name for the type.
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
            Self::RelatedTo => "related_to",
            Self::TextList => "text_list",
            Self::Address => "address",
        }
    }

    /// Whether a field of the type may feed full-text search: text, and
    /// an address through its lines (ADR 0041).
    pub fn may_be_searchable(self) -> bool {
        self.is_textual() || self == Self::Address
    }

    fn is_picklist(self) -> bool {
        matches!(self, Self::Picklist | Self::MultiPicklist)
    }

    fn is_numeric(self) -> bool {
        matches!(self, Self::Number | Self::Currency | Self::Percent)
    }

    fn may_be_unique(self) -> bool {
        matches!(
            self,
            Self::Text | Self::Email | Self::Phone | Self::Url | Self::Number
        )
    }

    fn is_textual(self) -> bool {
        matches!(
            self,
            Self::Text | Self::LongText | Self::Email | Self::Phone | Self::Url
        )
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ObjectDeleteBehaviour {
    Clear,
    Restrict,
}

impl ObjectDeleteBehaviour {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Restrict => "restrict",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ObjectShownForDecl {
    /// The picklist's name, as declared in the same object.
    pub field: String,
    /// Some of its values.
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectFieldOption {
    pub value: String,
    pub label: String,
    #[serde(default)]
    pub default: bool,
    /// Whether the value closes the record, and how (ADR 0037 §1). Only a
    /// single-value picklist's options may close it.
    #[serde(default, skip_serializing_if = "ObjectOptionOutcome::is_open")]
    pub outcome: ObjectOptionOutcome,
    /// A percentage from 0 to 100 the value carries (ADR 0037 §1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u8>,
}

/// What a picklist value means for a record's progress (ADR 0037 §1).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ObjectOptionOutcome {
    #[default]
    Open,
    Positive,
    Negative,
}

impl ObjectOptionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Positive => "positive",
            Self::Negative => "negative",
        }
    }

    pub fn is_open(&self) -> bool {
        *self == Self::Open
    }
}

/// Why a declared object or field is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectDeclIssue {
    pub object: String,
    /// The field, when the issue is about one.
    pub field: Option<String>,
    pub reason: &'static str,
}

/// Whether `name` is a valid unqualified engine name (ADR 0015 §3): a
/// lowercase letter, then lowercase letters, digits or single underscores,
/// at most 63 characters, not ending in an underscore.
pub fn valid_object_name(name: &str) -> bool {
    (1..=MAX_NAME_BYTES).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        && !name.ends_with('_')
        && !name.contains("__")
}

/// Whether a plugin id can be an engine namespace: dotted tokens that each
/// start with a lowercase letter and hold lowercase letters, digits or
/// underscores, and never `custom`.
pub fn valid_object_namespace(namespace: &str) -> bool {
    namespace != "custom"
        && (3..=100).contains(&namespace.len())
        && namespace.split('.').count() >= 2
        && namespace.split('.').all(|token| {
            token.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })
}

/// Whether a key prefix is a plugin prefix: a lowercase letter, then two
/// lowercase letters or digits. Workspace objects take digit-first ones.
pub fn valid_plugin_key_prefix(prefix: &str) -> bool {
    let bytes = prefix.as_bytes();
    bytes.len() == 3
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

fn printable(text: &str, max: usize) -> bool {
    let text = text.trim();
    !text.is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

/// Validates a plugin's object declarations. `dependencies` are the plugin
/// ids the manifest declares as dependencies, and `permissions` the
/// permission ids it declares, which are the only ones its fields may name.
pub fn validate_objects<'a>(
    plugin_id: &str,
    objects: &[ObjectDecl],
    dependencies: impl IntoIterator<Item = &'a str>,
    permissions: impl IntoIterator<Item = &'a str>,
) -> Result<(), ObjectDeclIssue> {
    validate_objects_with(plugin_id, objects, dependencies, [], permissions)
}

/// [`validate_objects`] for a plugin with optional dependencies (ADR 0035
/// G18): a related-to field's starting allowlist may also name their
/// objects, which the engine adds once they are in service. Lookups still
/// need a plugin the manifest depends on.
/// Whether `resource` is a record resource id `plugin_id` owns: the plugin
/// id, a dot, then dot-separated tokens of lowercase letters, digits and
/// hyphens, as ADR 0012 extension targets are.
pub fn valid_resource_of(plugin_id: &str, resource: &str) -> bool {
    resource
        .strip_prefix(plugin_id)
        .and_then(|suffix| suffix.strip_prefix('.'))
        .is_some_and(|suffix| {
            !suffix.is_empty()
                && suffix.len() <= 64
                && suffix.split('.').all(|token| {
                    !token.is_empty()
                        && token.bytes().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                        })
                })
        })
}

pub fn validate_objects_with<'a>(
    plugin_id: &str,
    objects: &[ObjectDecl],
    dependencies: impl IntoIterator<Item = &'a str>,
    optional: impl IntoIterator<Item = &'a str>,
    permissions: impl IntoIterator<Item = &'a str>,
) -> Result<(), ObjectDeclIssue> {
    if objects.is_empty() {
        return Ok(());
    }
    let dependencies: std::collections::BTreeSet<&str> = dependencies.into_iter().collect();
    let optional: std::collections::BTreeSet<&str> = optional.into_iter().collect();
    let permissions: std::collections::BTreeSet<&str> = permissions.into_iter().collect();
    let object_issue = |object: &ObjectDecl, reason| ObjectDeclIssue {
        object: object.name.clone(),
        field: None,
        reason,
    };
    if !valid_object_namespace(plugin_id) {
        return Err(object_issue(
            &objects[0],
            "the plugin id is not a valid object namespace: use dotted tokens of lowercase letters, digits and underscores",
        ));
    }
    if objects.len() > MAX_PLUGIN_OBJECTS {
        return Err(object_issue(
            &objects[0],
            "a plugin declares at most 20 objects",
        ));
    }
    let mut names = std::collections::BTreeSet::new();
    let mut prefixes = std::collections::BTreeSet::new();
    let mut resources = std::collections::BTreeSet::new();
    for object in objects {
        if let Some(resource) = &object.resource {
            if !valid_resource_of(plugin_id, resource) {
                return Err(object_issue(
                    object,
                    "resource must be a resource id in the plugin's own namespace, such as <plugin id>.person",
                ));
            }
            if !resources.insert(resource.as_str()) {
                return Err(object_issue(object, "two objects serve the same resource"));
            }
        }
        if !valid_object_name(&object.name) {
            return Err(object_issue(
                object,
                "name must be a lowercase letter followed by lowercase letters, digits or single underscores",
            ));
        }
        if !names.insert(object.name.as_str()) {
            return Err(object_issue(object, "duplicate object name"));
        }
        if !valid_plugin_key_prefix(&object.key_prefix) {
            return Err(object_issue(
                object,
                "key_prefix must be three characters: a lowercase letter, then lowercase letters or digits",
            ));
        }
        if !prefixes.insert(object.key_prefix.as_str()) {
            return Err(object_issue(object, "duplicate key prefix"));
        }
        if !printable(&object.label, MAX_LABEL_CHARS)
            || !printable(&object.plural_label, MAX_LABEL_CHARS)
            || object
                .name_label
                .as_deref()
                .is_some_and(|label| !printable(label, MAX_LABEL_CHARS))
        {
            return Err(object_issue(
                object,
                "labels must be 1 to 80 printable characters",
            ));
        }
        if object.description.as_deref().is_some_and(|description| {
            description.chars().count() > MAX_DESCRIPTION_CHARS
                || description
                    .chars()
                    .any(|character| character.is_control() && character != '\n')
        }) {
            return Err(object_issue(
                object,
                "description is too long or not printable",
            ));
        }
        if object.fields.len() > MAX_PLUGIN_OBJECT_FIELDS {
            return Err(object_issue(
                object,
                "an object declares at most 100 fields",
            ));
        }
    }
    for object in objects {
        let mut fields = std::collections::BTreeSet::new();
        for field in &object.fields {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some(field.name.clone()),
                reason,
            };
            if !valid_object_name(&field.name) {
                return Err(issue(
                    "name must be a lowercase letter followed by lowercase letters, digits or single underscores",
                ));
            }
            if !fields.insert(field.name.as_str()) {
                return Err(issue("duplicate field name"));
            }
            validate_field(plugin_id, &names, &dependencies, &optional, field).map_err(issue)?;
            if field.hierarchy
                && field.reference_object.as_deref()
                    != Some(format!("{plugin_id}:{}", object.name).as_str())
            {
                return Err(issue("only a lookup to its own object takes hierarchy"));
            }
            if let Some(shown_for) = &field.shown_for {
                // The picklist comes first, so the engine finds it when it
                // installs the field.
                let picklist = object
                    .fields
                    .iter()
                    .take_while(|earlier| earlier.name != field.name)
                    .find(|earlier| {
                        earlier.name == shown_for.field
                            && earlier.field_type == ObjectFieldType::Picklist
                    })
                    .ok_or_else(|| {
                        issue("shown_for names a picklist declared earlier in the same object")
                    })?;
                let values: std::collections::BTreeSet<&str> =
                    shown_for.values.iter().map(String::as_str).collect();
                if values.is_empty()
                    || values.len() != shown_for.values.len()
                    || values
                        .iter()
                        .any(|value| !picklist.options.iter().any(|option| option.value == *value))
                {
                    return Err(issue("shown_for names each of the picklist's values once"));
                }
            }
            for permission in [&field.read_permission, &field.write_permission]
                .into_iter()
                .flatten()
            {
                if !permissions.contains(permission.as_str()) {
                    return Err(issue(
                        "read and write permissions must be declared by this plugin",
                    ));
                }
            }
        }
        if object.related_actions.len() > MAX_PLUGIN_RELATED_ACTIONS {
            return Err(object_issue(
                object,
                "an object declares at most 10 related actions",
            ));
        }
        let mut actions = std::collections::BTreeSet::new();
        for action in &object.related_actions {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some(format!("related_actions/{}", action.name)),
                reason,
            };
            if !valid_object_name(&action.name) {
                return Err(issue(
                    "a related action's name must be a lowercase letter followed by lowercase letters, digits or single underscores",
                ));
            }
            if !actions.insert(action.name.as_str()) {
                return Err(issue("duplicate related action name"));
            }
            validate_related_action(plugin_id, object, action).map_err(issue)?;
        }
        if let Some(timeline) = &object.timeline {
            validate_timeline(object, timeline).map_err(|(part, reason)| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some(format!("timeline/{part}")),
                reason,
            })?;
        }
        if object.automations.len() > MAX_PLUGIN_AUTOMATIONS {
            return Err(ObjectDeclIssue {
                object: object.name.clone(),
                field: Some("automations".to_owned()),
                reason: "an object may declare at most 10 automations",
            });
        }
        let mut automations = std::collections::BTreeSet::new();
        for automation in &object.automations {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some(format!("automations/{}", automation.name)),
                reason,
            };
            if !valid_object_name(&automation.name) {
                return Err(issue(
                    "an automation's name must be a lowercase letter followed by lowercase letters, digits or single underscores",
                ));
            }
            if !automations.insert(automation.name.as_str()) {
                return Err(issue("duplicate automation name"));
            }
            validate_automation(object, automation).map_err(issue)?;
        }
        if object.quick_actions.len() > MAX_PLUGIN_QUICK_ACTIONS {
            return Err(ObjectDeclIssue {
                object: object.name.clone(),
                field: Some("quick_actions".to_owned()),
                reason: "an object may declare at most 10 quick actions",
            });
        }
        let mut quick_actions = std::collections::BTreeSet::new();
        for action in &object.quick_actions {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some(format!("quick_actions/{}", action.name)),
                reason,
            };
            if !valid_object_name(&action.name) {
                return Err(issue(
                    "a quick action's name must be a lowercase letter followed by lowercase letters, digits or single underscores",
                ));
            }
            if !quick_actions.insert(action.name.as_str()) {
                return Err(issue("duplicate quick action name"));
            }
            validate_quick_action(object, action).map_err(issue)?;
        }
        if object.validation_rules.len() > MAX_PLUGIN_VALIDATION_RULES {
            return Err(ObjectDeclIssue {
                object: object.name.clone(),
                field: Some("validation_rules".to_owned()),
                reason: "an object may declare at most 20 validation rules",
            });
        }
        let mut rules = std::collections::BTreeSet::new();
        for rule in &object.validation_rules {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some(format!("validation_rules/{}", rule.name)),
                reason,
            };
            if !valid_object_name(&rule.name) {
                return Err(issue(
                    "a validation rule's name must be a lowercase letter followed by lowercase letters, digits or single underscores",
                ));
            }
            if !rules.insert(rule.name.as_str()) {
                return Err(issue("duplicate validation rule name"));
            }
            validate_rule(object, rule).map_err(issue)?;
        }
        if let Some(name_from) = &object.name_from {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some("name_from".to_owned()),
                reason,
            };
            if !(2..=3).contains(&name_from.fields.len()) {
                return Err(issue("name_from names two or three fields"));
            }
            let mut seen = std::collections::BTreeSet::new();
            for name in &name_from.fields {
                let text = object
                    .fields
                    .iter()
                    .any(|field| field.name == *name && field.field_type == ObjectFieldType::Text);
                if !text {
                    return Err(issue("name_from names the object's own text fields"));
                }
                // The name is shown wherever the record is.
                if object
                    .fields
                    .iter()
                    .any(|field| field.name == *name && field.read_permission.is_some())
                {
                    return Err(issue("name_from names fields without a read permission"));
                }
                if !seen.insert(name.as_str()) {
                    return Err(issue("name_from names each field once"));
                }
            }
            if name_from.separator.chars().count() > MAX_NAME_SEPARATOR
                || name_from.separator.chars().any(char::is_control)
            {
                return Err(issue(
                    "name_from's separator has at most 5 printable characters",
                ));
            }
        }
        if let Some(name_auto) = &object.name_auto {
            let issue = |reason| ObjectDeclIssue {
                object: object.name.clone(),
                field: Some("name_auto".to_owned()),
                reason,
            };
            if object.name_from.is_some() {
                return Err(issue("a name is numbered or composed, not both"));
            }
            if name_auto.prefix.chars().count() > MAX_NAME_AUTO_PREFIX
                || name_auto.prefix.chars().any(char::is_control)
                || name_auto.prefix.contains('~')
                || name_auto.prefix != name_auto.prefix.trim_start()
            {
                return Err(issue(
                    "name_auto's prefix has at most 10 printable characters, without `~` or leading spaces",
                ));
            }
            if !(1..=MAX_NAME_AUTO_DIGITS).contains(&name_auto.digits) {
                return Err(issue("name_auto's digits is between 1 and 10"));
            }
        }
        if let Some(path_field) = &object.path_field {
            let is_picklist = object.fields.iter().any(|field| {
                field.name == *path_field && field.field_type == ObjectFieldType::Picklist
            });
            if !is_picklist {
                return Err(ObjectDeclIssue {
                    object: object.name.clone(),
                    field: Some("path_field".to_owned()),
                    reason: "path_field must name one of the object's single-value picklist fields",
                });
            }
        }
        let field_type = |name: &str| {
            object
                .fields
                .iter()
                .find(|field| field.name == name)
                .map(|field| field.field_type)
        };
        let start_type =
            match &object.calendar_start {
                None => None,
                Some(start) => match field_type(start) {
                    Some(kind @ (ObjectFieldType::Date | ObjectFieldType::DateTime)) => Some(kind),
                    _ => return Err(ObjectDeclIssue {
                        object: object.name.clone(),
                        field: Some("calendar_start".to_owned()),
                        reason:
                            "calendar_start must name one of the object's date or date-time fields",
                    }),
                },
            };
        if let Some(end) = &object.calendar_end {
            let fits = start_type.is_some()
                && object.calendar_start.as_deref() != Some(end.as_str())
                && field_type(end) == start_type;
            if !fits {
                return Err(ObjectDeclIssue {
                    object: object.name.clone(),
                    field: Some("calendar_end".to_owned()),
                    reason: "calendar_end needs calendar_start and must name another of the object's fields of the start's type",
                });
            }
        }
        if let Some(pin) = &object.device_pin {
            validate_device_pin(objects, object, pin)?;
        }
    }
    Ok(())
}

/// Checks a device pin's related records against the plugin's objects. The
/// engine checks its filter and cap when it installs the plugin.
fn validate_device_pin(
    objects: &[ObjectDecl],
    object: &ObjectDecl,
    pin: &DevicePinDecl,
) -> Result<(), ObjectDeclIssue> {
    let issue = |reason| ObjectDeclIssue {
        object: object.name.clone(),
        field: Some("device_pin".to_owned()),
        reason,
    };
    if pin.filter.trim().is_empty() || pin.filter.len() > MAX_DEVICE_PIN_FILTER {
        return Err(issue(
            "device_pin's filter is a condition of at most 2,000 characters",
        ));
    }
    if pin.lookups.len() + pin.children.len() > MAX_DEVICE_PIN_RELATED {
        return Err(issue("device_pin keeps at most 5 related sets"));
    }
    for lookup in &pin.lookups {
        let is_lookup = object
            .fields
            .iter()
            .any(|field| field.name == *lookup && field.field_type == ObjectFieldType::Lookup);
        if !is_lookup {
            return Err(issue(
                "device_pin's lookups must name the object's lookup fields",
            ));
        }
    }
    let pinned = |reference: &Option<String>| {
        reference
            .as_deref()
            .and_then(|reference| reference.rsplit_once(':'))
            .is_some_and(|(_, name)| name == object.name)
    };
    for child in &pin.children {
        let points_here = objects
            .iter()
            .find(|candidate| candidate.name == child.object)
            .and_then(|candidate| {
                candidate
                    .fields
                    .iter()
                    .find(|field| field.name == child.field)
            })
            .is_some_and(|field| {
                field.field_type == ObjectFieldType::Lookup && pinned(&field.reference_object)
            });
        if !points_here {
            return Err(issue(
                "device_pin's children must name one of the plugin's objects and its lookup field to this object",
            ));
        }
    }
    Ok(())
}

/// Checks a starting automation against the object that declares it. The
/// engine checks its formulas when it adds it.
/// Checks a quick action against the object that declares it.
fn validate_quick_action(
    object: &ObjectDecl,
    action: &QuickActionDecl,
) -> Result<(), &'static str> {
    if !printable(&action.label, MAX_LABEL_CHARS) {
        return Err("a quick action's label must be 1 to 80 printable characters");
    }
    let stored =
        |name: &str| name == "name" || object.fields.iter().any(|field| field.name == name);
    if action.fields.len() > MAX_RELATED_ACTION_FIELDS
        || action.presets.len() > MAX_RELATED_ACTION_PRESETS
    {
        return Err("a quick action asks for at most 20 fields and sets at most 20 presets");
    }
    if action.fields.is_empty() && action.presets.is_empty() {
        return Err("a quick action asks for a field or sets a preset");
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in &action.fields {
        if !stored(name) {
            return Err("a quick action asks only for the object's own fields");
        }
        if !seen.insert(name.as_str()) {
            return Err("a quick action asks for each field once");
        }
    }
    if !action.presets.keys().all(|name| stored(name)) {
        return Err("a quick action presets only the object's own fields");
    }
    if let Some(condition) = &action.offered_when {
        let Some(field) = object.fields.iter().find(|field| {
            field.name == condition.field && field.field_type == ObjectFieldType::Picklist
        }) else {
            return Err("offered_when names one of the object's single-value picklists");
        };
        if condition.values.is_empty() || condition.values.len() > MAX_OFFERED_WHEN_VALUES {
            return Err("offered_when names 1 to 50 values");
        }
        let mut seen = std::collections::BTreeSet::new();
        for value in &condition.values {
            if !field.options.iter().any(|option| &option.value == value) {
                return Err("offered_when names only the picklist's values");
            }
            if !seen.insert(value.as_str()) {
                return Err("offered_when names each value once");
            }
        }
    }
    if let Some(message) = &action.message {
        crate::messages::validate_action_message(message)?;
    }
    if let Some(journey) = &action.journey {
        if !object.fields.iter().any(|field| {
            field.name == journey.address && field.field_type == ObjectFieldType::Address
        }) {
            return Err("a journey leads to one of the object's address fields");
        }
        if action.presets.is_empty() {
            return Err("a quick action with a journey sets a value, which says that it is on");
        }
        if journey.undo.as_ref().is_some_and(|undo| {
            undo == &action.name || !object.quick_actions.iter().any(|other| &other.name == undo)
        }) {
            return Err("a journey is taken back by another of the object's quick actions");
        }
        // It is one tap on the way there, after one question.
        if object.quick_actions.iter().any(|other| {
            Some(&other.name) == journey.undo.as_ref()
                && (!other.fields.is_empty() || other.message.is_some())
        }) {
            return Err(
                "the action that takes a journey back neither asks for fields nor prepares a message",
            );
        }
    }
    Ok(())
}

/// Checks a validation rule's text and error field. Its condition is
/// checked by the engine, against the installed objects.
fn validate_rule(object: &ObjectDecl, rule: &ValidationRuleDecl) -> Result<(), &'static str> {
    let condition = rule.condition.trim();
    if condition.is_empty() || rule.condition.chars().count() > MAX_PLUGIN_RULE_CONDITION {
        return Err("a validation rule's condition must be a formula of at most 3900 characters");
    }
    if !printable(&rule.message, MAX_PLUGIN_RULE_MESSAGE) {
        return Err("a validation rule's message must be 1 to 255 printable characters");
    }
    if rule
        .description
        .as_deref()
        .is_some_and(|text| text.chars().count() > MAX_DESCRIPTION_CHARS)
    {
        return Err("a validation rule's description has at most 1000 characters");
    }
    if let Some(field) = &rule.error_field {
        if field != "name" && !object.fields.iter().any(|declared| declared.name == *field) {
            return Err("a validation rule's error field is one of the object's own fields");
        }
    }
    Ok(())
}

fn validate_automation(
    object: &ObjectDecl,
    automation: &ObjectAutomationDecl,
) -> Result<(), &'static str> {
    let formula = |text: &str| {
        !text.trim().is_empty() && text.chars().count() <= MAX_PLUGIN_AUTOMATION_FORMULA
    };
    if automation
        .condition
        .as_deref()
        .is_some_and(|text| !formula(text))
    {
        return Err("an automation's condition must be a formula of at most 2000 characters");
    }
    if automation.set.is_empty() || automation.set.len() > MAX_PLUGIN_AUTOMATION_VALUES {
        return Err("an automation must set between 1 and 20 fields");
    }
    let mut set = std::collections::BTreeSet::new();
    for value in &automation.set {
        // Plugins declare no formula fields, so every declared field is stored.
        if !object.fields.iter().any(|field| field.name == value.field) {
            return Err("an automation sets only the object's own stored fields");
        }
        if !set.insert(value.field.as_str()) {
            return Err("an automation sets each field once");
        }
        if !formula(&value.formula) {
            return Err("an automation's values must be formulas of at most 2000 characters");
        }
    }
    Ok(())
}

/// Checks a timeline declaration against the object that makes it. The
/// error names the part at fault: `through`, `date` or `open`.
fn validate_timeline(
    object: &ObjectDecl,
    timeline: &TimelineDecl,
) -> Result<(), (&'static str, &'static str)> {
    let declared = |name: &str| object.fields.iter().find(|field| field.name == name);
    if timeline.through.is_empty() || timeline.through.len() > MAX_TIMELINE_THROUGH {
        return Err(("through", "a timeline is reached through 1 to 5 fields"));
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in &timeline.through {
        if !seen.insert(name.as_str()) {
            return Err(("through", "a timeline names each through field once"));
        }
        match declared(name) {
            Some(field)
                if matches!(
                    field.field_type,
                    ObjectFieldType::Lookup | ObjectFieldType::RelatedTo
                ) => {}
            _ => {
                return Err((
                    "through",
                    "through must name the object's lookup or related-to fields",
                ))
            }
        }
    }
    match declared(&timeline.date) {
        Some(field)
            if matches!(
                field.field_type,
                ObjectFieldType::Date | ObjectFieldType::DateTime
            ) =>
        {
            if !field.indexed {
                return Err((
                    "date",
                    "the timeline date must be indexed: the timeline filters and sorts on it",
                ));
            }
        }
        _ => {
            return Err((
                "date",
                "date must name one of the object's date or date-time fields",
            ))
        }
    }
    match &timeline.open {
        None | Some(TimelineOpenDecl::Keyword(TimelineOpenKeyword::Upcoming)) => {}
        Some(TimelineOpenDecl::Field { field, equals }) => match declared(field) {
            Some(picklist) if picklist.field_type == ObjectFieldType::Picklist => {
                if !picklist
                    .options
                    .iter()
                    .any(|option| option.value == *equals)
                {
                    return Err(("open", "open.equals must be one of the picklist's options"));
                }
                if !picklist.indexed {
                    return Err((
                        "open",
                        "the open picklist must be indexed: the timeline filters on it",
                    ));
                }
            }
            _ => {
                return Err((
                    "open",
                    "open.field must name one of the object's picklist fields",
                ))
            }
        },
    }
    Ok(())
}

/// Checks a related action against the object that declares it: its field
/// is one of the object's related-to fields, its form asks for fields the
/// object has, and its presets are constants of the right type.
fn validate_related_action(
    plugin_id: &str,
    object: &ObjectDecl,
    action: &RelatedActionDecl,
) -> Result<(), &'static str> {
    if !printable(&action.label, MAX_LABEL_CHARS) {
        return Err("label must be 1 to 80 printable characters");
    }
    let declared = |name: &str| -> Option<&ObjectFieldDecl> {
        let short = name.strip_prefix(plugin_id)?.strip_prefix(':')?;
        object.fields.iter().find(|field| field.name == short)
    };
    match object
        .fields
        .iter()
        .find(|field| field.name == action.field)
    {
        Some(field) if field.field_type == ObjectFieldType::RelatedTo => {}
        _ => return Err("field must name one of the object's related-to fields"),
    }
    let target = format!("{plugin_id}:{}", action.field);
    if action.fields.is_empty() || action.fields.len() > MAX_RELATED_ACTION_FIELDS {
        return Err("a related action asks for 1 to 20 fields");
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in &action.fields {
        if !seen.insert(name.as_str()) {
            return Err("a related action asks for each field once");
        }
        if *name == target {
            return Err("the related-to field is set to the current record, not asked for");
        }
        if name != "name" && declared(name).is_none() {
            return Err("fields must be `name` or API names of the object's declared fields");
        }
    }
    if action.presets.len() > MAX_RELATED_ACTION_PRESETS {
        return Err("a related action sets at most 20 presets");
    }
    for (name, value) in &action.presets {
        if *name == target {
            return Err("the related-to field is set to the current record, not preset");
        }
        let valid = if name == "name" {
            value
                .as_str()
                .is_some_and(|text| printable(text, MAX_PRESET_TEXT_CHARS))
        } else {
            match declared(name) {
                Some(field) => preset_fits(field, value),
                None => {
                    return Err(
                        "presets must name `name` or API names of the object's declared fields",
                    )
                }
            }
        };
        if !valid {
            return Err("a preset must be a constant of its field's type: an active option of a picklist, a number, true or false, or text");
        }
    }
    Ok(())
}

const MAX_PRESET_TEXT_CHARS: usize = 255;

/// Whether a preset is a constant the field accepts. The engine checks it
/// again, with its own value rules, when it adds the action to an object.
fn preset_fits(field: &ObjectFieldDecl, value: &Value) -> bool {
    let option = |text: &str| field.options.iter().any(|option| option.value == text);
    let date = |text: &str| {
        let bytes = text.as_bytes();
        bytes.len() == 10
            && bytes.iter().enumerate().all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            })
            && matches!(text[5..7].parse::<u8>(), Ok(1..=12))
            && matches!(text[8..10].parse::<u8>(), Ok(1..=31))
    };
    match field.field_type {
        ObjectFieldType::Text
        | ObjectFieldType::LongText
        | ObjectFieldType::Email
        | ObjectFieldType::Phone
        | ObjectFieldType::Url => value.as_str().is_some_and(|text| {
            let limit = field
                .max_length
                .and_then(|length| usize::try_from(length).ok())
                .unwrap_or(MAX_PRESET_TEXT_CHARS);
            !text.trim().is_empty() && text.chars().count() <= limit
        }),
        ObjectFieldType::Number | ObjectFieldType::Currency | ObjectFieldType::Percent => {
            value.as_f64().is_some_and(f64::is_finite)
        }
        ObjectFieldType::Boolean => value.is_boolean(),
        ObjectFieldType::Date => value.as_str().is_some_and(date),
        ObjectFieldType::DateTime => value.as_str().is_some_and(|text| {
            text.len() > 19 && text.get(..10).is_some_and(date) && text.as_bytes()[10] == b'T'
        }),
        ObjectFieldType::Picklist => value.as_str().is_some_and(option),
        ObjectFieldType::MultiPicklist => value.as_array().is_some_and(|items| {
            !items.is_empty() && items.iter().all(|item| item.as_str().is_some_and(option))
        }),
        // Up to 50 distinct values of up to 80 printable characters.
        ObjectFieldType::TextList => value.as_array().is_some_and(|items| {
            let mut seen = std::collections::BTreeSet::new();
            !items.is_empty()
                && items.len() <= 50
                && items.iter().all(|item| {
                    item.as_str().is_some_and(|text| {
                        let text = text.trim();
                        !text.is_empty()
                            && text.chars().count() <= 80
                            && !text.chars().any(char::is_control)
                            && seen.insert(text.to_lowercase())
                    })
                })
        }),
        // A record id belongs to one workspace; a manifest cannot know it.
        ObjectFieldType::Lookup | ObjectFieldType::RelatedTo => false,
        // An address is a record's own data, never a preset (ADR 0041).
        ObjectFieldType::Address => false,
    }
}

fn validate_field(
    plugin_id: &str,
    own_objects: &std::collections::BTreeSet<&str>,
    dependencies: &std::collections::BTreeSet<&str>,
    optional: &std::collections::BTreeSet<&str>,
    field: &ObjectFieldDecl,
) -> Result<(), &'static str> {
    let kind = field.field_type;
    if !printable(&field.label, MAX_LABEL_CHARS) {
        return Err("label must be 1 to 80 printable characters");
    }
    // Governance declarations, with the engine's rules (ADR 0035 G9).
    let purpose = field.purpose.as_deref().map(str::trim);
    if purpose
        .is_some_and(|purpose| purpose.is_empty() || purpose.chars().count() > MAX_PURPOSE_CHARS)
    {
        return Err("purpose must be 1 to 4000 characters");
    }
    if field
        .data_classification
        .is_some_and(|class| class != ObjectDataClassification::Public)
        && purpose.is_none()
    {
        return Err("a classified field that is not public states its purpose");
    }
    if field.data_classification == Some(ObjectDataClassification::Sensitive) && !field.encrypted {
        return Err("a sensitive field is declared encrypted");
    }
    if field.retention_days.is_some_and(|days| days < 1) {
        return Err("retention_days must be a positive number of days");
    }
    if field.description.as_deref().is_some_and(|description| {
        description.chars().count() > MAX_DESCRIPTION_CHARS
            || description
                .chars()
                .any(|character| character.is_control() && character != '\n')
    }) {
        return Err("description is too long or not printable");
    }
    match (kind, field.max_length) {
        (ObjectFieldType::Text, Some(length))
            if !(1..=MAX_PLUGIN_TEXT_LENGTH).contains(&length) =>
        {
            return Err("max_length of a text field must be between 1 and 255");
        }
        (ObjectFieldType::LongText, Some(length))
            if !(1..=MAX_PLUGIN_LONG_TEXT_LENGTH).contains(&length) =>
        {
            return Err("max_length of a long text field must be between 1 and 131072");
        }
        (ObjectFieldType::Email, Some(length))
            if !(1..=MAX_PLUGIN_EMAIL_LENGTH).contains(&length) =>
        {
            return Err("max_length of an email field must be between 1 and 320");
        }
        (ObjectFieldType::Text | ObjectFieldType::LongText | ObjectFieldType::Email, _)
        | (_, None) => {}
        (_, Some(_)) => return Err("only text and email fields take max_length"),
    }
    match (kind.is_numeric(), field.scale) {
        (true, Some(scale)) if !(0..=MAX_PLUGIN_FIELD_SCALE).contains(&scale) => {
            return Err("scale must be between 0 and 8");
        }
        (false, Some(_)) => return Err("only number, currency and percent fields take scale"),
        _ => {}
    }
    if field.unique && !kind.may_be_unique() {
        return Err("only text, email, phone, URL and number fields can be unique");
    }
    if field.searchable && !kind.may_be_searchable() {
        return Err("only text and address fields can be searchable");
    }
    if kind.is_picklist() {
        if field.options.is_empty() || field.options.len() > MAX_PLUGIN_FIELD_OPTIONS {
            return Err("picklist fields need 1 to 200 options");
        }
        let mut values = std::collections::BTreeSet::new();
        for option in &field.options {
            if !printable(&option.value, 255)
                || !printable(&option.label, MAX_LABEL_CHARS)
                || !values.insert(option.value.trim().to_lowercase())
            {
                return Err("options need distinct values and printable labels");
            }
            // A workspace's own values on an extensible picklist start with
            // `custom:` (ADR 0045 E7), so a plugin's never meet them.
            if option.value.trim().to_lowercase().starts_with("custom:") {
                return Err("a plugin's option values cannot start with custom:");
            }
        }
        if kind == ObjectFieldType::Picklist
            && field.options.iter().filter(|option| option.default).count() > 1
        {
            return Err("a picklist has at most one default option");
        }
        if field
            .options
            .iter()
            .any(|option| option.weight.is_some_and(|weight| weight > 100))
        {
            return Err("an option's weight is a percentage from 0 to 100");
        }
        if kind != ObjectFieldType::Picklist
            && field.options.iter().any(|option| !option.outcome.is_open())
        {
            return Err("only a single-value picklist's options may have an outcome");
        }
    } else if !field.options.is_empty() {
        return Err("only picklist fields take options");
    } else if field.extensible {
        return Err("only picklist fields can be extensible");
    }
    let target_allowed = |target: &str| -> bool {
        let Some((namespace, name)) = target.split_once(':') else {
            return false;
        };
        if !valid_object_name(name) {
            return false;
        }
        if namespace == plugin_id {
            own_objects.contains(name)
        } else {
            valid_object_namespace(namespace) && dependencies.contains(namespace)
        }
    };
    match (kind, field.reference_object.as_deref()) {
        (ObjectFieldType::Lookup, Some(target)) if target_allowed(target) => {}
        (ObjectFieldType::Lookup, _) => {
            return Err("a lookup needs a reference_object: one of this plugin's objects, or an object of a plugin it depends on");
        }
        (_, Some(_)) => return Err("only lookup fields take reference_object"),
        (_, None) => {}
    }
    if kind == ObjectFieldType::RelatedTo {
        // The workspace's administrators choose the rest (ADR 0033 §2).
        if field.reference_objects.len() > MAX_PLUGIN_REFERENCE_OBJECTS {
            return Err("a related-to field allows at most 10 objects");
        }
        let mut seen = std::collections::BTreeSet::new();
        for target in &field.reference_objects {
            // An optional dependency's objects join the allowlist once they
            // are in service (ADR 0035 G18).
            let optional_target = target.split_once(':').is_some_and(|(namespace, name)| {
                valid_object_name(name) && optional.contains(namespace)
            });
            if !target_allowed(target) && !optional_target {
                return Err("related-to targets must be this plugin's objects, or objects of plugins it depends on or optionally depends on");
            }
            if !seen.insert(target.as_str()) {
                return Err("related-to targets must be distinct");
            }
        }
    } else if !field.reference_objects.is_empty() {
        return Err("only related-to fields take reference_objects");
    }
    if field.delete_behaviour.is_some() && kind != ObjectFieldType::Lookup {
        return Err("only lookup fields take delete_behaviour");
    }
    Ok(())
}
