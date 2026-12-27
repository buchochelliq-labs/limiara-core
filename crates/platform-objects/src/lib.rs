#![forbid(unsafe_code)]
//! The kernel object engine (ADR 0015).
//!
//! Objects and fields are metadata; records of every object live in one
//! generic store with standard fields as columns, custom values in a document
//! validated against field metadata, and typed pivots for indexes,
//! uniqueness and references. The engine is domain-neutral: it knows about
//! objects, fields and records, never about any business concept.
//!
//! - [`naming`] decides API names and public-ID key prefixes.
//! - [`model`] holds definitions, inputs and records.
//! - [`values`] validates and normalises record values and derives the
//!   pivot rows that index them.
//! - [`store`] is the storage port with PostgreSQL and SQLite adapters.
//! - [`quick_actions`] holds administrator-defined record shortcuts
//!   (ADR 0032).
//! - [`assistant_policy`] decides what a device's assistant bridge may
//!   reach (ADR 0034 §4).
//! - [`drafts`] holds the workspace's record draft expiry (ADR 0036);
//!   drafts themselves never reach the engine.
//! - [`service`] authorises, validates and records evidence for every change.
//! - [`plugin_objects`] installs, upgrades, suspends and resumes the objects
//!   a plugin declares (ADR 0033 §2).

pub mod access;
pub mod action_messages;
pub mod address;
pub mod app_cards;
pub mod apps;
pub mod arrival_prompts;
pub mod assistant_policy;
pub mod automation;
pub mod bin_list;
pub mod bin_removal;
pub mod bulk;
pub mod composite;
pub mod dashboard_cards;
pub mod dashboard_layouts;
pub mod device_clock;
pub mod device_exports;
pub mod device_pins;
pub mod drafts;
pub mod events;
pub mod field_security;
pub mod file_fields;
pub mod file_values;
pub mod formula;
pub mod formula_fields;
pub mod guided_creates;
pub mod held_conflicts;
pub mod import;
pub mod local_drafts;
pub mod model;
pub mod naming;
pub mod personal_widgets;
pub mod phone;
pub mod plugin_objects;
pub mod plugin_reports;
pub mod progress_activities;
pub mod push;
pub mod query;
pub mod quick_actions;
pub mod record_calls;
pub mod record_files;
mod record_paths;
pub mod record_places;
pub mod recycle_bin;
pub mod related;
pub mod related_actions;
pub mod reminders;
pub mod removal_date;
pub mod replica;
pub mod replica_definitions;
pub mod replica_observer;
pub mod reports;
pub mod rules;
pub mod search;
pub mod service;
pub mod sharing;
pub mod source;
pub mod store;
pub mod sync;
pub mod timeline;
pub mod translations;
pub mod value_check;
pub mod values;
pub mod workspace_settings;

pub use access::{ObjectAccess, ObjectCaller};
pub use action_messages::{
    message_refused_char, ActionMessage, ActionMessageTemplate, MergeField, MessageSender,
    PreparedMessage, UpdateActionMessage,
};
pub use app_cards::{AppReportCard, MAX_APP_REPORT_CARDS};
pub use apps::{AppItemKind, PluginAppIssue, ResolvedApp, ResolvedAppItem};
pub use assistant_policy::{
    AssistantMarker, AssistantPolicy, AssistantSettings, MarkedQuickAction, StoredAssistantPolicy,
    UpdateAssistantPolicy, UpdateAssistantSettings, WorkspaceAssistantPolicy,
};
pub use bin_list::{BelongsTo, BinPage, BinRequest, BinRow, BinType, Kept, BIN_SEARCH_WINDOW};
pub use bin_removal::{
    BinBatch, BinChoice, BinContents, BinCounts, BinDeleted, BinDeletion, BinDeletionQuestion,
    BinEmptied, BinStays,
};
pub use dashboard_cards::{
    CardAnswer, CardBody, CardCompare, CardField, CardJourney, CardMap, CardRecord,
    CardRecordOnMap, CardReport, ResolvedCard, MAX_REPORT_CARD_ROWS,
};
pub use dashboard_layouts::{
    DashboardLayout, LayoutWidget, PutDashboardLayout, WidgetSize, DASHBOARD_LAYOUT_INVALID,
    MAX_LAYOUT_WIDGETS, MAX_LAYOUT_WIDGET_ID,
};
pub use device_clock::{DeviceClock, TrustedReading};
pub use device_pins::{DevicePin, DevicePinChild};
pub use drafts::{
    DraftSettings, UpdateDraftSettings, DRAFT_EXPIRY_DAYS_DEFAULT, DRAFT_EXPIRY_DAYS_MAX,
    DRAFT_EXPIRY_DAYS_MIN,
};
pub use field_security::{FieldAccess, FieldSecurity, FIELD_NOT_WRITABLE};
pub use file_fields::{
    AcceptedFile, ChangedAfterSigning, CleanImage, FileDetails, FileSave, FileTarget, ImageRefused,
    PhotoSource, RefusedFile, RemovedFile, Unprepared,
};
pub use guided_creates::{
    PluginGuidedCreateIssue, ResolvedCreateOption, ResolvedCreateRecord, ResolvedGuidedCreate,
    ResolvedGuidedStep, ResolvedRelationship, ResolvedSet,
};
pub use held_conflicts::{
    ConflictChoice, ConflictReview, DroppedChange, HeldConflict, HeldConflictRow, ReviewedField,
    SettledConflict, CHOICE_INVALID, CONFLICT_AVAILABLE, CONFLICT_NOT_HELD, CONFLICT_UNAVAILABLE,
};
pub use local_drafts::{
    kept_draft_key, returned_draft_key, LocalDraft, LocalDraftNotices, PutLocalDraft,
    KEPT_ACCESS_LOST, KEPT_DRAFT_KIND, KEPT_NOT_WRITABLE, LOCAL_DRAFTS_MAX, LOCAL_DRAFT_BYTES_MAX,
};
pub use model::*;
pub use personal_widgets::{
    PersonalWidget, PutPersonalWidget, WidgetCompare, WidgetKind, MAX_PERSONAL_WIDGETS,
    MAX_WIDGET_LABEL, MAX_WIDGET_QUERY, PERSONAL_WIDGET_INVALID, PERSONAL_WIDGET_PREFIX,
    PERSONAL_WIDGET_UNUSABLE,
};
pub use plugin_objects::{AllowlistJoined, ObjectsWoken, PluginObjectsInstalled};
pub use push::{PushAnswer, PushBatch, PushOperation, PushReport, StepFetch};
pub use query::{QueryColumn, QueryRequest, QueryResult};
pub use recycle_bin::{
    purge_recycle_bin, ClearedLookup, LookupRestore, PurgeOutcome, PurgeRun, SkipReason,
    RECYCLE_BIN_RETENTION, RECYCLE_BIN_RETENTION_DAYS,
};
pub use related::{RelatedList, RelatedTarget, Relationship};
pub use removal_date::{
    OwnPurge, RemovalBin, RemovalFiles, RemovalState, RemovalStatus, SystemWallClock, WallClock,
    REMOVED_FILES_BATCH,
};
pub use replica::{
    Applied, Choices, DeleteConflict, FieldConflict, Lease, Merge, RemoteRecord, Side,
    TrustedClock, TrustedInstant,
};
pub use replica_definitions::{
    DefinitionsApplied, RemoteAssistantPolicy, RemoteAssistantSettings, RemoteField, RemoteObject,
    RemoteQuickAction, RemoteRollup, RemoteRule,
};
pub use replica_observer::{
    LocalChange, LocalChanges, ReplicaEvent, ReplicaObserver, RetiredObject,
};
pub use reports::{CreateReport, Report, ReportChart, ReportVisibility, UpdateReport};
pub use search::{SearchGroup, SearchHit, SearchRequest};
pub use service::{FieldDeletionPreview, FieldRules, MutationContext, ObjectService};
pub use sharing::{GranteeKind, RecordRights, RecordShare, ShareAccess, Visibility};
pub use source::{Assistant, MutationSource, SourceDetail, SourceKind};
pub use store::{ObjectStore, ObjectTx, RollupQuery};
pub use timeline::{Timeline, TimelineDetail, TimelineItem};
pub use value_check::{CheckedPhone, CheckedValue};
pub use workspace_settings::{
    system_time_zone, AddressLookup, Clock, UpdateWorkspaceSettings, WorkspaceSettings,
    ADDRESS_LOOKUP_PLATFORMS,
};

use serde::Serialize;
use thiserror::Error;

/// The engine's execution context and event source (ADR 0010, ADR 0015).
pub const ENGINE_CONTEXT: &str = "platform.objects";

/// System permission to define objects, fields and object permissions.
pub const OBJECTS_MANAGE_PERMISSION: &str = "objects.manage";
/// System permission to change the workspace's own settings, such as its
/// default theme (ADR 0047 §9, ADR 0042 §1).
pub const WORKSPACE_SETTINGS_MANAGE_PERMISSION: &str = "workspace.settings.manage";
/// System permission to change the workspace's map settings, such as
/// whether address lookup is on (ADR 0041 §12, ADR 0046 §4.3).
pub const MAPS_SETTINGS_MANAGE_PERMISSION: &str = "maps.settings.manage";
/// System permission to turn Allow Add to Contacts on or off: whether
/// members may save a record's person to their phone's own Contacts (ADR
/// 0052 §2).
pub const CONTACTS_EXPORT_MANAGE_PERMISSION: &str = "contacts.export.manage";
/// System permission to read every record of every object.
pub const RECORDS_VIEW_ALL_PERMISSION: &str = "records.view_all";
/// System permission to read, change and delete every record.
pub const RECORDS_MODIFY_ALL_PERMISSION: &str = "records.modify_all";
/// Change the owner of records someone else owns (Salesforce "Transfer
/// Record"; ADR 0016).
pub const RECORDS_TRANSFER_PERMISSION: &str = "records.transfer";
/// Share reports with the workspace and change or delete anyone's
/// (ADR 0027).
pub const REPORTS_MANAGE_PERMISSION: &str = "reports.manage";

/// One problem with a request, addressed to a field where possible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationIssue {
    pub field: String,
    pub code: &'static str,
    pub detail: String,
}

impl ValidationIssue {
    pub fn new(field: impl Into<String>, code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            code,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Error)]
pub enum ObjectError {
    #[error("not found")]
    NotFound,
    #[error("permission denied")]
    PermissionDenied,
    #[error("validation failed")]
    Validation(Vec<ValidationIssue>),
    #[error("version conflict")]
    VersionConflict,
    /// A state conflict other than a version, with a stable code such as
    /// `objects.duplicate_api_name` or `records.duplicate_value`.
    #[error("conflict: {0}")]
    Conflict(&'static str),
    /// The caller may not do this to the fields named, with a stable code
    /// such as `records.field_not_writable` (G5).
    #[error("refused: {0}")]
    Refused(&'static str, Vec<ValidationIssue>),
    #[error("database error")]
    Database(#[from] sqlx::Error),
    #[error("internal invariant violated")]
    Invariant,
}

impl ObjectError {
    pub fn invalid(
        field: impl Into<String>,
        code: &'static str,
        detail: impl Into<String>,
    ) -> Self {
        Self::Validation(vec![ValidationIssue::new(field, code, detail)])
    }

    /// Whether a database error is a unique-constraint violation.
    pub fn is_unique_violation(error: &sqlx::Error) -> bool {
        error
            .as_database_error()
            .is_some_and(|error| error.is_unique_violation())
    }
}
