#![forbid(unsafe_code)]
pub mod apps;
pub mod arrival;
pub mod calls;
pub mod cards;
pub mod guided;
pub mod languages;
pub mod messages;
pub mod objects;
pub mod progress;
pub mod reminders;
pub mod reports;
pub mod themes;
pub mod translations;
pub mod ui;

pub use apps::{AppDecl, AppItem, AppItemDecl, AppPageDecl, AppViewDecl};
pub use arrival::ArrivalPromptDecl;
pub use calls::{CallNumberDecl, RecordCallDecl};
pub use cards::{CardCompareDecl, CardPresentation, CardRef, CardTargetDecl, DashboardCardDecl};
pub use guided::{
    CreateOptionDecl, CreateRecordDecl, GuidedCreateDecl, GuidedStepDecl, GuidedStepKind,
    StepRelationshipDecl,
};
pub use progress::{EarlierStateDecl, ProgressActivityDecl};
pub use reminders::ReminderDecl;
pub use reports::{ReportChartDecl, ReportDecl};

pub use objects::{
    DevicePinChildDecl, DevicePinDecl, JourneyDecl, ObjectDecl, ObjectDeleteBehaviour,
    ObjectFieldDecl, ObjectFieldOption, ObjectFieldType, ObjectSharingDecl, ObjectShownForDecl,
    OfferedWhenDecl, QuickActionDecl, RelatedActionDecl, TimelineDecl, TimelineOpenDecl,
    TimelineOpenKeyword, ValidationRuleDecl,
};

use regex::Regex;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Runtime {
    Native,
    Wasm,
    ExternalService,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Compatibility {
    pub platform: VersionReq,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Entrypoints {
    pub api: Option<bool>,
    pub worker: Option<bool>,
    pub web: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionDecl {
    pub id: String,
    pub description: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EventDecls {
    #[serde(default)]
    pub publish: Vec<EventType>,
    #[serde(default)]
    pub consume: Vec<EventType>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventType {
    #[serde(rename = "type")]
    pub event_type: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UiDecl {
    #[serde(default)]
    pub navigation: Vec<NavigationItem>,
    #[serde(default)]
    pub resources: Vec<UiFileReference>,
    #[serde(default)]
    pub pages: Vec<UiFileReference>,
    #[serde(default)]
    pub fragments: Vec<UiFileReference>,
    #[serde(default)]
    pub extensions: Vec<UiFileReference>,
    #[serde(default)]
    pub components: Vec<UiFileReference>,
    /// Places in this plugin's pages where an administrator may put fields
    /// other plugins add to its resources (ADR 0012).
    #[serde(default)]
    pub field_zones: Vec<FieldZoneDecl>,
}

/// A named place on a host page that can hold extension fields.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FieldZoneDecl {
    /// Short id, unique per resource, for example `details`.
    pub id: String,
    /// The host resource whose extension fields may be placed here.
    pub resource: String,
    pub label: String,
    pub kind: FieldZoneKind,
    /// The page and node the zone's fields are rendered in.
    pub page: String,
    pub node: String,
    /// Fields an administrator has not arranged appear in the default zone
    /// of each kind; at most one per resource and kind.
    #[serde(default)]
    pub default: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum FieldZoneKind {
    /// Read-only field lists on a record page.
    Display,
    /// Editable fields on a record form.
    Form,
    /// Columns of a record list.
    List,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiFileReference {
    pub id: String,
    pub path: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NavigationItem {
    pub id: String,
    pub label: String,
    pub route: String,
    pub icon: Option<String>,
    pub order: i32,
    #[serde(default)]
    pub permission: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Capabilities {
    #[serde(default)]
    pub database: bool,
    #[serde(default)]
    pub audit: bool,
    #[serde(default)]
    pub event_publish: Vec<String>,
    /// Event types the plugin may receive through declared worker consumers.
    #[serde(default)]
    pub event_consume: Vec<String>,
    #[serde(default)]
    pub outbound_http: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub object_storage: bool,
}
/// Background work a plugin contributes to the worker.
///
/// Declarations are inert data: the worker runs only contributions that are
/// both declared here and linked as trusted native code, and only for tenants
/// whose installation is active.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WorkerDecl {
    #[serde(default)]
    pub consumers: Vec<ConsumerDecl>,
    #[serde(default)]
    pub jobs: Vec<JobDecl>,
}
/// A durable event consumer. The id is the stable inbox consumer identity and
/// must never be reused for different semantics.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConsumerDecl {
    pub id: String,
    pub events: Vec<String>,
}
/// A recurring tenant-scoped job with a fixed interval.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JobDecl {
    pub id: String,
    pub interval_seconds: u32,
}
pub const MIN_JOB_INTERVAL_SECONDS: u32 = 60;
pub const MAX_JOB_INTERVAL_SECONDS: u32 = 7 * 24 * 60 * 60;
const MAX_CONTRIBUTION_ID_BYTES: usize = 100;
/// Storage backends a plugin's linked store adapters support (ADR 0013).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "lowercase")]
pub enum StorageBackend {
    Postgres,
    Sqlite,
}

impl StorageBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Postgres => "postgres",
            Self::Sqlite => "sqlite",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StorageDecl {
    /// Backends the plugin ships store adapters for. Empty means the plugin
    /// predates ADR 0013 and supports PostgreSQL only.
    #[serde(default)]
    pub backends: Vec<StorageBackend>,
}

/// Additions this plugin makes to other plugins' records (ADR 0012).
///
/// Declarations are inert data. The kernel extension service decides at
/// runtime whether each field is active, and hosts store values only through
/// that service.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ExtensionsDecl {
    #[serde(default)]
    pub fields: Vec<ExtensionFieldDecl>,
}

/// One simple field added to a record resource owned by another plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtensionFieldDecl {
    /// The plugin that owns the target resource.
    pub host: String,
    /// The host resource the field is added to, for example
    /// `platform.contacts.person`.
    pub target: String,
    /// Short field key, unique per target within this plugin.
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    pub field_type: ExtensionFieldType,
    #[serde(default)]
    pub options: Vec<ExtensionFieldOption>,
    /// Maximum characters for text fields; defaults to
    /// [`DEFAULT_EXTENSION_TEXT_LENGTH`].
    #[serde(default)]
    pub max_length: Option<u16>,
    /// Permission, declared by this plugin, that lets a user read the field.
    pub read_permission: String,
    /// Permission, declared by this plugin, that lets a user write the field.
    pub write_permission: String,
    #[serde(default)]
    pub classification: Option<ui::DataClassification>,
}

/// Value types an extension may store with a host record.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionFieldType {
    Text,
    Number,
    Boolean,
    Date,
    Choice,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionFieldOption {
    pub value: String,
    pub label: String,
}

pub const MAX_EXTENSION_FIELDS: usize = 100;
pub const DEFAULT_EXTENSION_TEXT_LENGTH: u16 = 500;
pub const MAX_EXTENSION_TEXT_LENGTH: u16 = 2000;
pub const MAX_EXTENSION_OPTIONS: usize = 50;
const MAX_EXTENSION_LABEL_CHARS: usize = 80;
const MAX_EXTENSION_DESCRIPTION_CHARS: usize = 300;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Entitlements {
    #[serde(default)]
    pub required: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PluginDistribution {
    CoreOob,
    FirstParty,
    ThirdParty,
    LocalDevelopment,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SupplyChain {
    pub distribution: Option<PluginDistribution>,
    pub source_repository: Option<String>,
    pub source_revision: Option<String>,
    pub build_provenance: Option<String>,
    pub artifact_digest: Option<String>,
    pub artifact_path: Option<String>,
    pub signature: Option<String>,
    pub sbom: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum DependencyReason {
    Composition,
    Extension,
    EventContract,
    ReadModel,
    CapabilityProvider,
    MigrationOrder,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DependencyDecl {
    pub version: VersionReq,
    #[serde(default)]
    pub reasons: Vec<DependencyReason>,
    pub description: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub manifest_version: u16,
    pub id: String,
    pub name: String,
    pub version: Version,
    pub description: String,
    pub runtime: Runtime,
    pub compatibility: Compatibility,
    #[serde(default)]
    pub entrypoints: Entrypoints,
    #[serde(default)]
    pub dependencies: BTreeMap<String, DependencyDecl>,
    /// Plugins this one works with when a workspace has them, without
    /// needing them (ADR 0035 G18). A related-to field's starting allowlist
    /// may name their objects, which join it once they are in service. An
    /// optional dependency grants nothing: it only allows naming.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub optional_dependencies: BTreeMap<String, DependencyDecl>,
    #[serde(default)]
    pub permissions: Vec<PermissionDecl>,
    #[serde(default)]
    pub events: EventDecls,
    #[serde(default)]
    pub ui: UiDecl,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub worker: WorkerDecl,
    #[serde(default)]
    pub extensions: ExtensionsDecl,
    /// Engine objects the plugin declares in its own namespace (ADR 0033
    /// §2), created or migrated in a workspace when it enables the plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ObjectDecl>,
    /// Saved reports the plugin declares (ADR 0037 §5), added to a
    /// workspace when it enables the plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<ReportDecl>,
    /// Apps the plugin declares (ADR 0041 §6): named, ordered navigation
    /// that grants nothing, resolved for each member by the kernel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<AppDecl>,
    /// Dashboard cards the plugin declares (ADR 0041 §5), for the Today
    /// homes of apps, answered for each member by the kernel.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dashboard_cards: Vec<DashboardCardDecl>,
    /// Who the Call button of a record of one of the plugin's objects dials
    /// (ADR 0041 §8), on its page and on a `next` card that shows it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub record_calls: Vec<RecordCallDecl>,
    /// Guided creates the plugin declares (ADR 0046): step-by-step
    /// journeys that make one of its objects and the records around it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guided_creates: Vec<GuidedCreateDecl>,
    /// Arrival prompts the plugin declares (ADR 0041 §13): which records a
    /// device may ask about when its member arrives at their address.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrival_prompts: Vec<ArrivalPromptDecl>,
    /// Activities in progress the plugin declares (ADR 0054 §2): which
    /// records a device may show as in progress on its lock screen, under
    /// the plugin's own fixed words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress_activities: Vec<ProgressActivityDecl>,
    /// Reminders the plugin declares (ADR 0054 §2): before which records a
    /// device may remind its member, under the plugin's own fixed words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminders: Vec<ReminderDecl>,
    /// Themes the plugin declares (ADR 0047): inert token data the host
    /// checks and draws, offered to every member of a workspace that
    /// enables the plugin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<themes::ThemeDecl>,
    #[serde(default)]
    pub storage: StorageDecl,
    #[serde(default)]
    pub entitlements: Entitlements,
    #[serde(default)]
    pub supply_chain: SupplyChain,
    pub configuration: Option<BTreeMap<String, String>>,
    pub checksum: Option<String>,
    pub signature: Option<String>,
    pub sbom: Option<String>,
    /// The language the manifest's own labels are in (ADR 0042 §4).
    #[serde(default = "Manifest::default_source_language")]
    pub source_language: String,
    /// The labels in other languages, read from the package's
    /// `locales/<language>.toml`, never written in `plugin.toml`.
    #[serde(default, skip_serializing_if = "translations::Translations::is_empty")]
    pub translations: translations::Translations,
}
#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("manifest parse failed: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("unsupported manifest version {0}")]
    Version(u16),
    #[error("invalid plugin id {0}")]
    Id(String),
    #[error("platform version {platform} incompatible with {requirement}")]
    Incompatible {
        platform: Version,
        requirement: VersionReq,
    },
    #[error("core out-of-box plugin {id} is missing supply-chain field {field}")]
    MissingCoreSupplyChainField { id: String, field: &'static str },
    #[error("invalid UI metadata reference {id}: {reason}")]
    InvalidUiReference { id: String, reason: String },
    #[error("invalid worker contribution {id}: {reason}")]
    InvalidWorkerContribution { id: String, reason: &'static str },
    #[error("invalid storage declaration: {0}")]
    InvalidStorage(&'static str),
    #[error("invalid field zone {resource}/{id}: {reason}")]
    InvalidFieldZone {
        resource: String,
        id: String,
        reason: &'static str,
    },
    #[error("invalid extension field {target}/{key}: {reason}")]
    InvalidExtensionField {
        target: String,
        key: String,
        reason: &'static str,
    },
    #[error("invalid object {object}: {reason}")]
    InvalidObject {
        object: String,
        reason: &'static str,
    },
    #[error("invalid report {report}: {reason}")]
    InvalidReport {
        report: String,
        reason: &'static str,
    },
    #[error("invalid app {app}: {reason}")]
    InvalidApp { app: String, reason: &'static str },
    #[error("invalid dashboard card {card}: {reason}")]
    InvalidDashboardCard { card: String, reason: &'static str },
    #[error("invalid record calls for {object}: {reason}")]
    InvalidRecordCall {
        object: String,
        reason: &'static str,
    },
    #[error("invalid guided create {guided_create}: {reason}")]
    InvalidGuidedCreate {
        guided_create: String,
        reason: &'static str,
    },
    #[error("invalid arrival prompt {prompt}: {reason}")]
    InvalidArrivalPrompt {
        prompt: String,
        reason: &'static str,
    },
    #[error("invalid activity in progress {activity}: {reason}")]
    InvalidProgressActivity {
        activity: String,
        reason: &'static str,
    },
    #[error("invalid reminder {reminder}: {reason}")]
    InvalidReminder {
        reminder: String,
        reason: &'static str,
    },
    /// A theme refused under ADR 0047 §6, with its stable reason and where.
    #[error("invalid theme {theme}: {reason}")]
    InvalidTheme { theme: String, reason: String },
    /// Translations refused under ADR 0042 §4, with their stable code.
    #[error("{0}")]
    Translation(translations::TranslationIssue),
    #[error("invalid object field {object}/{field}: {reason}")]
    InvalidObjectField {
        object: String,
        field: String,
        reason: &'static str,
    },
}
impl From<translations::TranslationIssue> for ManifestError {
    fn from(issue: translations::TranslationIssue) -> Self {
        Self::Translation(issue)
    }
}
impl ManifestError {
    /// The stable code a refusal carries: a translation's own, or
    /// `plugin.manifest`.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Translation(issue) => issue.code,
            _ => "plugin.manifest",
        }
    }
}
impl Manifest {
    fn default_source_language() -> String {
        languages::Language::ENGLISH.as_str().to_owned()
    }
    /// Reads a `plugin.toml` alone, without the package's locale files.
    /// [`Self::parse_package`] reads both.
    pub fn parse_toml(input: &str) -> Result<Self, ManifestError> {
        let m: Manifest = toml::from_str(input)?;
        if !m.translations.is_empty() {
            return Err(translations::TranslationIssue {
                code: translations::INVALID_FILE,
                language: String::new(),
                key: "translations".to_owned(),
                reason: "translations are given in locales/<language>.toml",
            }
            .into());
        }
        m.validate(&Version::new(0, 1, 0))?;
        Ok(m)
    }
    pub fn validate(&self, platform: &Version) -> Result<(), ManifestError> {
        if self.manifest_version != 1 {
            return Err(ManifestError::Version(self.manifest_version));
        }
        let re = Regex::new(r"^[a-z0-9]+(\.[a-z0-9-]+)+$").expect("valid regex");
        if !re.is_match(&self.id) {
            return Err(ManifestError::Id(self.id.clone()));
        }
        if !self.compatibility.platform.matches(platform) {
            return Err(ManifestError::Incompatible {
                platform: platform.clone(),
                requirement: self.compatibility.platform.clone(),
            });
        }
        self.check_source_language()?;
        if self.supply_chain.distribution == Some(PluginDistribution::CoreOob) {
            for (field, value) in [
                ("source_repository", &self.supply_chain.source_repository),
                ("source_revision", &self.supply_chain.source_revision),
                ("build_provenance", &self.supply_chain.build_provenance),
                ("artifact_digest", &self.supply_chain.artifact_digest),
                ("artifact_path", &self.supply_chain.artifact_path),
                ("signature", &self.supply_chain.signature),
                ("sbom", &self.supply_chain.sbom),
            ] {
                if value.as_deref().unwrap_or_default().is_empty() {
                    return Err(ManifestError::MissingCoreSupplyChainField {
                        id: self.id.clone(),
                        field,
                    });
                }
            }
        }
        validate_ui_references(&self.ui)?;
        self.validate_worker_contributions()?;
        self.validate_extension_fields()?;
        self.validate_objects()?;
        reports::validate_reports(&self.reports).map_err(|issue| ManifestError::InvalidReport {
            report: issue.report,
            reason: issue.reason,
        })?;
        let scope = apps::AppScope {
            plugin_id: &self.id,
            objects: &self.objects,
            reports: &self.reports,
            cards: &self.dashboard_cards,
            dependencies: self
                .dependencies
                .keys()
                .chain(self.optional_dependencies.keys())
                .map(String::as_str)
                .collect(),
        };
        cards::validate_cards(&self.dashboard_cards, &scope).map_err(|issue| {
            ManifestError::InvalidDashboardCard {
                card: issue.card,
                reason: issue.reason,
            }
        })?;
        calls::validate_record_calls(&self.record_calls, &scope).map_err(|issue| {
            ManifestError::InvalidRecordCall {
                object: issue.object,
                reason: issue.reason,
            }
        })?;
        apps::validate_apps(&self.apps, &scope).map_err(|issue| ManifestError::InvalidApp {
            app: issue.app,
            reason: issue.reason,
        })?;
        guided::validate_guided_creates(
            &self.guided_creates,
            &guided::GuidedScope {
                plugin_id: &self.id,
                objects: &self.objects,
                dependencies: scope.dependencies.clone(),
            },
        )
        .map_err(|issue| ManifestError::InvalidGuidedCreate {
            guided_create: issue.guided_create,
            reason: issue.reason,
        })?;
        arrival::validate_arrival_prompts(&self.arrival_prompts, &self.id, &self.objects).map_err(
            |issue| ManifestError::InvalidArrivalPrompt {
                prompt: issue.prompt,
                reason: issue.reason,
            },
        )?;
        progress::validate_progress_activities(&self.progress_activities, &self.objects).map_err(
            |issue| ManifestError::InvalidProgressActivity {
                activity: issue.activity,
                reason: issue.reason,
            },
        )?;
        reminders::validate_reminders(&self.reminders, &self.objects).map_err(|issue| {
            ManifestError::InvalidReminder {
                reminder: issue.reminder,
                reason: issue.reason,
            }
        })?;
        themes::validate_themes(&self.themes).map_err(|issue| ManifestError::InvalidTheme {
            theme: issue.theme,
            reason: issue.reason,
        })?;
        self.validate_field_zones()?;
        let mut backends = self.storage.backends.clone();
        backends.sort();
        backends.dedup();
        if backends.len() != self.storage.backends.len() {
            return Err(ManifestError::InvalidStorage("duplicate storage backend"));
        }
        Ok(())
    }

    /// Whether the plugin's linked store adapters support `backend`.
    pub fn supports_storage(&self, backend: StorageBackend) -> bool {
        if self.storage.backends.is_empty() {
            backend == StorageBackend::Postgres
        } else {
            self.storage.backends.contains(&backend)
        }
    }

    fn validate_objects(&self) -> Result<(), ManifestError> {
        for optional in self.optional_dependencies.keys() {
            if optional == &self.id || self.dependencies.contains_key(optional) {
                return Err(ManifestError::InvalidObject {
                    object: optional.clone(),
                    reason: "an optional dependency cannot be the plugin itself or one of its dependencies",
                });
            }
        }
        objects::validate_objects_with(
            &self.id,
            &self.objects,
            self.dependencies.keys().map(String::as_str),
            self.optional_dependencies.keys().map(String::as_str),
            self.permissions
                .iter()
                .map(|permission| permission.id.as_str()),
        )
        .map_err(|issue| match issue.field {
            Some(field) => ManifestError::InvalidObjectField {
                object: issue.object,
                field,
                reason: issue.reason,
            },
            None => ManifestError::InvalidObject {
                object: issue.object,
                reason: issue.reason,
            },
        })
    }

    fn validate_field_zones(&self) -> Result<(), ManifestError> {
        let zones = &self.ui.field_zones;
        let invalid = |zone: &FieldZoneDecl, reason| ManifestError::InvalidFieldZone {
            resource: zone.resource.clone(),
            id: zone.id.clone(),
            reason,
        };
        let id_pattern = Regex::new(r"^[a-z][a-z0-9-]{0,39}$").expect("valid regex");
        let node_pattern = Regex::new(r"^[a-z0-9][a-z0-9_.-]{0,99}$").expect("valid regex");
        let mut ids = std::collections::BTreeSet::new();
        let mut defaults = std::collections::BTreeSet::new();
        for zone in zones {
            if !id_pattern.is_match(&zone.id) {
                return Err(invalid(zone, "id must be a short lowercase identifier"));
            }
            if !self
                .ui
                .resources
                .iter()
                .any(|resource| resource.id == zone.resource)
            {
                return Err(invalid(zone, "resource must be declared by this plugin"));
            }
            if !self.ui.pages.iter().any(|page| page.id == zone.page) {
                return Err(invalid(zone, "page must be declared by this plugin"));
            }
            if !node_pattern.is_match(&zone.node) {
                return Err(invalid(zone, "node must be a page node id"));
            }
            let label = zone.label.trim();
            if label.is_empty()
                || label.chars().count() > MAX_EXTENSION_LABEL_CHARS
                || label.chars().any(char::is_control)
            {
                return Err(invalid(zone, "label must be 1 to 80 printable characters"));
            }
            if !ids.insert((zone.resource.as_str(), zone.id.as_str())) {
                return Err(invalid(zone, "duplicate zone id for this resource"));
            }
            if zone.default && !defaults.insert((zone.resource.as_str(), zone.kind)) {
                return Err(invalid(zone, "only one default zone per resource and kind"));
            }
        }
        Ok(())
    }

    fn validate_extension_fields(&self) -> Result<(), ManifestError> {
        let fields = &self.extensions.fields;
        if fields.is_empty() {
            return Ok(());
        }
        let invalid = |field: &ExtensionFieldDecl, reason| ManifestError::InvalidExtensionField {
            target: field.target.clone(),
            key: field.key.clone(),
            reason,
        };
        if fields.len() > MAX_EXTENSION_FIELDS {
            return Err(invalid(&fields[0], "too many extension fields"));
        }
        let plugin_id = Regex::new(r"^[a-z0-9]+(\.[a-z0-9-]+)+$").expect("valid regex");
        let key_pattern = Regex::new(r"^[a-z][a-z0-9_]{0,39}$").expect("valid regex");
        let option_pattern = Regex::new(r"^[a-z0-9][a-z0-9_-]{0,39}$").expect("valid regex");
        let declared_permissions = self
            .permissions
            .iter()
            .map(|permission| permission.id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let mut seen = std::collections::BTreeSet::new();
        for field in fields {
            if !plugin_id.is_match(&field.host) {
                return Err(invalid(field, "host must be a plugin id"));
            }
            if field.host == self.id {
                return Err(invalid(field, "a plugin cannot extend its own resources"));
            }
            let extends_host = self
                .dependencies
                .get(&field.host)
                .is_some_and(|dependency| {
                    dependency.reasons.contains(&DependencyReason::Extension)
                });
            if !extends_host {
                return Err(invalid(
                    field,
                    "host must be a dependency declared with the extension reason",
                ));
            }
            let in_host_namespace = field
                .target
                .strip_prefix(field.host.as_str())
                .and_then(|suffix| suffix.strip_prefix('.'))
                .is_some_and(|suffix| {
                    !suffix.is_empty()
                        && suffix.len() <= MAX_CONTRIBUTION_ID_BYTES
                        && suffix.split('.').all(|token| {
                            !token.is_empty()
                                && token.bytes().all(|byte| {
                                    byte.is_ascii_lowercase()
                                        || byte.is_ascii_digit()
                                        || byte == b'-'
                                })
                        })
                });
            if !in_host_namespace {
                return Err(invalid(
                    field,
                    "target must be a resource id owned by the host",
                ));
            }
            if !key_pattern.is_match(&field.key) {
                return Err(invalid(
                    field,
                    "key must be a short lowercase identifier starting with a letter",
                ));
            }
            if !seen.insert((field.target.as_str(), field.key.as_str())) {
                return Err(invalid(field, "duplicate key for this target"));
            }
            let label = field.label.trim();
            if label.is_empty()
                || label.chars().count() > MAX_EXTENSION_LABEL_CHARS
                || label.chars().any(char::is_control)
            {
                return Err(invalid(field, "label must be 1 to 80 printable characters"));
            }
            if field.description.as_deref().is_some_and(|description| {
                description.chars().count() > MAX_EXTENSION_DESCRIPTION_CHARS
                    || description
                        .chars()
                        .any(|character| character.is_control() && character != '\n')
            }) {
                return Err(invalid(field, "description is too long or not printable"));
            }
            for permission in [&field.read_permission, &field.write_permission] {
                if !declared_permissions.contains(permission.as_str()) {
                    return Err(invalid(
                        field,
                        "read and write permissions must be declared by this plugin",
                    ));
                }
            }
            let is_choice = field.field_type == ExtensionFieldType::Choice;
            if is_choice
                && (field.options.is_empty() || field.options.len() > MAX_EXTENSION_OPTIONS)
            {
                return Err(invalid(field, "choice fields need 1 to 50 options"));
            }
            if !is_choice && !field.options.is_empty() {
                return Err(invalid(field, "only choice fields take options"));
            }
            let mut option_values = std::collections::BTreeSet::new();
            for option in &field.options {
                let label = option.label.trim();
                if !option_pattern.is_match(&option.value)
                    || !option_values.insert(option.value.as_str())
                    || label.is_empty()
                    || label.chars().count() > MAX_EXTENSION_LABEL_CHARS
                    || label.chars().any(char::is_control)
                {
                    return Err(invalid(
                        field,
                        "options need unique lowercase values and printable labels",
                    ));
                }
            }
            match (field.field_type, field.max_length) {
                (ExtensionFieldType::Text, Some(length))
                    if length == 0 || length > MAX_EXTENSION_TEXT_LENGTH =>
                {
                    return Err(invalid(field, "max_length must be between 1 and 2000"));
                }
                (ExtensionFieldType::Text, _) | (_, None) => {}
                (_, Some(_)) => {
                    return Err(invalid(field, "only text fields take max_length"));
                }
            }
        }
        Ok(())
    }

    fn validate_worker_contributions(&self) -> Result<(), ManifestError> {
        let worker = &self.worker;
        if worker.consumers.is_empty() && worker.jobs.is_empty() {
            return Ok(());
        }
        let invalid = |id: &str, reason| ManifestError::InvalidWorkerContribution {
            id: id.to_owned(),
            reason,
        };
        if self.entrypoints.worker != Some(true) {
            let id = worker
                .consumers
                .first()
                .map(|consumer| consumer.id.as_str())
                .or_else(|| worker.jobs.first().map(|job| job.id.as_str()))
                .unwrap_or_default();
            return Err(invalid(
                id,
                "worker contributions require entrypoints.worker",
            ));
        }
        let declared_consume = self
            .events
            .consume
            .iter()
            .map(|event| event.event_type.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let mut ids = std::collections::BTreeSet::new();
        let contribution_ids = worker
            .consumers
            .iter()
            .map(|consumer| consumer.id.as_str())
            .chain(worker.jobs.iter().map(|job| job.id.as_str()));
        for id in contribution_ids {
            if !self.owns_contribution_id(id) {
                return Err(invalid(
                    id,
                    "id must be a bounded lowercase identifier under the plugin id",
                ));
            }
            if !ids.insert(id) {
                return Err(invalid(id, "duplicate worker contribution id"));
            }
        }
        for consumer in &worker.consumers {
            if consumer.events.is_empty() {
                return Err(invalid(
                    &consumer.id,
                    "consumer must declare at least one event",
                ));
            }
            for event in &consumer.events {
                if !safe_event_type(event) {
                    return Err(invalid(
                        &consumer.id,
                        "consumed event types must be dotted lowercase identifiers without wildcards",
                    ));
                }
                if !declared_consume.contains(event.as_str())
                    || !self.capabilities.event_consume.contains(event)
                {
                    return Err(invalid(
                        &consumer.id,
                        "consumed events must be declared in events.consume and capabilities.event_consume",
                    ));
                }
            }
        }
        for job in &worker.jobs {
            if !(MIN_JOB_INTERVAL_SECONDS..=MAX_JOB_INTERVAL_SECONDS)
                .contains(&job.interval_seconds)
            {
                return Err(invalid(
                    &job.id,
                    "job interval is outside the supported range",
                ));
            }
        }
        Ok(())
    }

    /// Whether a contribution id is a safe identifier namespaced by this plugin.
    pub fn owns_contribution_id(&self, id: &str) -> bool {
        id.len() <= MAX_CONTRIBUTION_ID_BYTES
            && id
                .strip_prefix(self.id.as_str())
                .and_then(|suffix| suffix.strip_prefix('.'))
                .is_some_and(|suffix| {
                    suffix
                        .as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_lowercase)
                        && suffix
                            .as_bytes()
                            .last()
                            .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                        && suffix.bytes().all(|byte| {
                            byte.is_ascii_lowercase()
                                || byte.is_ascii_digit()
                                || matches!(byte, b'.' | b'-')
                        })
                })
    }
}

/// A broker-safe event type: at least two dotted tokens of lowercase letters,
/// digits, and hyphens. Rejects NATS wildcards, whitespace, and empty tokens.
fn safe_event_type(value: &str) -> bool {
    value.len() <= 200
        && value.split('.').count() >= 2
        && value.split('.').all(|token| {
            !token.is_empty()
                && token
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

fn validate_ui_references(ui: &UiDecl) -> Result<(), ManifestError> {
    let id_pattern = Regex::new(r"^[a-z0-9]+([.-][a-z0-9-]+)+$").expect("valid regex");
    for references in [
        &ui.resources,
        &ui.pages,
        &ui.fragments,
        &ui.extensions,
        &ui.components,
    ] {
        let mut ids = std::collections::BTreeSet::new();
        for reference in references {
            if !id_pattern.is_match(&reference.id) {
                return Err(ManifestError::InvalidUiReference {
                    id: reference.id.clone(),
                    reason: "id must be a stable dotted or namespaced lowercase identifier".into(),
                });
            }
            if !ids.insert(&reference.id) {
                return Err(ManifestError::InvalidUiReference {
                    id: reference.id.clone(),
                    reason: "duplicate id in the same metadata collection".into(),
                });
            }
            let path = std::path::Path::new(&reference.path);
            if path.is_absolute()
                || reference.path.contains("..")
                || reference.path.contains('\\')
                || !reference.path.ends_with(".json")
            {
                return Err(ManifestError::InvalidUiReference {
                    id: reference.id.clone(),
                    reason: "path must be a relative forward-slash JSON path without traversal"
                        .into(),
                });
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        Manifest, ManifestError, ObjectFieldType, PluginDistribution, TimelineOpenDecl,
        TimelineOpenKeyword,
    };

    fn base_manifest(extra: &str) -> String {
        format!(
            r#"
manifest_version = 1
id = "platform.contacts"
name = "Contacts"
version = "0.1.0"
description = "People and organisations"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

{extra}
"#
        )
    }

    #[test]
    fn core_oob_plugins_require_complete_supply_chain_metadata() {
        let err = Manifest::parse_toml(&base_manifest(
            r#"
[supply_chain]
distribution = "core-oob"
"#,
        ))
        .expect_err("core plugins without provenance must be rejected");

        assert!(matches!(
            err,
            ManifestError::MissingCoreSupplyChainField {
                field: "source_repository",
                ..
            }
        ));
    }

    #[test]
    fn core_oob_plugins_accept_complete_supply_chain_metadata() {
        Manifest::parse_toml(&base_manifest(
            r#"
[supply_chain]
distribution = "core-oob"
source_repository = "https://example.invalid/limiara"
source_revision = "0123456789abcdef0123456789abcdef01234567"
build_provenance = "https://example.invalid/provenance/platform.contacts.intoto.jsonl"
artifact_digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000"
artifact_path = "artifact/native.link"
signature = "https://example.invalid/signatures/platform.contacts.sig"
sbom = "https://example.invalid/sbom/platform.contacts.spdx.json"
"#,
        ))
        .expect("complete core plugin provenance should validate");
    }

    #[test]
    fn navigation_only_manifests_remain_compatible() {
        Manifest::parse_toml(&base_manifest(
            r#"
[[ui.navigation]]
id = "contacts"
label = "Contacts"
route = "/contacts"
order = 10
"#,
        ))
        .expect("existing navigation-only manifests remain valid");
    }

    const WORKER_FIXTURE: &str = r#"
[entrypoints]
worker = true

[[events.consume]]
type = "platform.contacts.person-created.v1"

[capabilities]
event_consume = ["platform.contacts.person-created.v1"]

[[worker.consumers]]
id = "platform.contacts.timeline-v1"
events = ["platform.contacts.person-created.v1"]

[[worker.jobs]]
id = "platform.contacts.digest-v1"
interval_seconds = 3600
"#;

    #[test]
    fn worker_contributions_are_namespaced_declared_and_bounded() {
        let manifest =
            Manifest::parse_toml(&base_manifest(WORKER_FIXTURE)).expect("valid worker fixture");
        assert_eq!(manifest.worker.consumers.len(), 1);
        assert_eq!(manifest.worker.jobs[0].interval_seconds, 3600);

        for (from, to) in [
            ("worker = true", "worker = false"),
            (
                "id = \"platform.contacts.timeline-v1\"",
                "id = \"platform.other.timeline-v1\"",
            ),
            (
                "id = \"platform.contacts.digest-v1\"",
                "id = \"platform.contacts.timeline-v1\"",
            ),
            (
                "id = \"platform.contacts.digest-v1\"",
                "id = \"platform.contacts.Digest\"",
            ),
            (
                "event_consume = [\"platform.contacts.person-created.v1\"]",
                "event_consume = []",
            ),
            ("interval_seconds = 3600", "interval_seconds = 1"),
            ("platform.contacts.person-created.v1", "platform.contacts.>"),
        ] {
            let fixture = WORKER_FIXTURE.replace(from, to);
            assert_ne!(fixture, WORKER_FIXTURE, "{from}");
            let error = Manifest::parse_toml(&base_manifest(&fixture))
                .expect_err("invalid worker contribution must be rejected");
            assert!(
                matches!(error, ManifestError::InvalidWorkerContribution { .. }),
                "{from}: {error}"
            );
        }
    }

    const EXTENSION_FIXTURE: &str = r#"
manifest_version = 1
id = "example.loyalty"
name = "Loyalty"
version = "0.1.0"
description = "Loyalty tiers"
runtime = "native"

[compatibility]
platform = ">=0.1.0,<0.2.0"

[dependencies."platform.contacts"]
version = ">=0.1.0,<0.2.0"
reasons = ["extension"]

[dependencies."example.billing"]
version = "^1.0.0"
reasons = ["extension", "event-contract"]

[[permissions]]
id = "loyalty.tier.read"
description = "Read loyalty tiers"
[[permissions]]
id = "loyalty.tier.write"
description = "Change loyalty tiers"

[[extensions.fields]]
host = "platform.contacts"
target = "platform.contacts.person"
key = "tier"
label = "Loyalty tier"
field_type = "choice"
options = [{ value = "gold", label = "Gold" }, { value = "silver", label = "Silver" }]
read_permission = "loyalty.tier.read"
write_permission = "loyalty.tier.write"

[[extensions.fields]]
host = "platform.contacts"
target = "platform.contacts.organisation"
key = "tier"
label = "Account tier"
field_type = "text"
max_length = 40
read_permission = "loyalty.tier.read"
write_permission = "loyalty.tier.write"

[[extensions.fields]]
host = "example.billing"
target = "example.billing.account"
key = "member_since"
label = "Member since"
field_type = "date"
read_permission = "loyalty.tier.read"
write_permission = "loyalty.tier.write"
"#;

    #[test]
    fn one_plugin_may_extend_several_hosts_and_resources() {
        let manifest = Manifest::parse_toml(EXTENSION_FIXTURE).expect("valid extension fixture");
        let targets = manifest
            .extensions
            .fields
            .iter()
            .map(|field| field.target.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            targets,
            [
                "platform.contacts.person",
                "platform.contacts.organisation",
                "example.billing.account"
            ]
        );
        assert_eq!(
            manifest.extensions.fields[0].field_type,
            super::ExtensionFieldType::Choice
        );
    }

    #[test]
    fn extension_fields_only_add_declared_namespaced_typed_values() {
        for (from, to) in [
            (
                "host = \"platform.contacts\"\ntarget = \"platform.contacts.person\"",
                "host = \"example.loyalty\"\ntarget = \"example.loyalty.person\"",
            ),
            (
                "reasons = [\"extension\"]",
                "reasons = [\"composition\"]",
            ),
            (
                "target = \"platform.contacts.person\"",
                "target = \"platform.other.person\"",
            ),
            (
                "target = \"platform.contacts.person\"",
                "target = \"platform.contacts\"",
            ),
            ("key = \"tier\"\nlabel = \"Loyalty", "key = \"Tier\"\nlabel = \"Loyalty"),
            ("label = \"Loyalty tier\"", "label = \"  \""),
            (
                "write_permission = \"loyalty.tier.write\"\n\n[[extensions.fields]]\nhost = \"platform.contacts\"\ntarget = \"platform.contacts.organisation\"",
                "write_permission = \"contacts.people.write\"\n\n[[extensions.fields]]\nhost = \"platform.contacts\"\ntarget = \"platform.contacts.organisation\"",
            ),
            (
                "options = [{ value = \"gold\", label = \"Gold\" }, { value = \"silver\", label = \"Silver\" }]",
                "options = []",
            ),
            (
                "options = [{ value = \"gold\", label = \"Gold\" }, { value = \"silver\", label = \"Silver\" }]",
                "options = [{ value = \"gold\", label = \"Gold\" }, { value = \"gold\", label = \"Again\" }]",
            ),
            ("max_length = 40", "max_length = 4000"),
            (
                "field_type = \"date\"",
                "field_type = \"date\"\nmax_length = 10",
            ),
            (
                "field_type = \"date\"",
                "field_type = \"date\"\noptions = [{ value = \"a\", label = \"A\" }]",
            ),
        ] {
            let fixture = EXTENSION_FIXTURE.replacen(from, to, 1);
            assert_ne!(fixture, EXTENSION_FIXTURE, "{from}");
            match Manifest::parse_toml(&fixture) {
                Err(ManifestError::InvalidExtensionField { .. }) => {}
                other => panic!("{from}: expected rejection, got {other:?}"),
            }
        }
    }

    #[test]
    fn duplicate_keys_per_target_are_rejected() {
        let fixture = EXTENSION_FIXTURE.replacen(
            "target = \"platform.contacts.organisation\"",
            "target = \"platform.contacts.person\"",
            1,
        );
        assert!(matches!(
            Manifest::parse_toml(&fixture),
            Err(ManifestError::InvalidExtensionField {
                reason: "duplicate key for this target",
                ..
            })
        ));
    }

    #[test]
    fn field_zones_name_own_resources_pages_and_one_default_per_kind() {
        let fixture = r#"
[[ui.resources]]
id = "platform.contacts.person"
path = "ui/resources/person.json"

[[ui.pages]]
id = "platform.contacts.person-detail"
path = "ui/pages/person-detail.json"

[[ui.field_zones]]
id = "details"
resource = "platform.contacts.person"
label = "Contact information"
kind = "display"
page = "platform.contacts.person-detail"
node = "person-identity-summary"
default = true

[[ui.field_zones]]
id = "highlights"
resource = "platform.contacts.person"
label = "Highlights"
kind = "display"
page = "platform.contacts.person-detail"
node = "person-highlights"
"#;
        let manifest = Manifest::parse_toml(&base_manifest(fixture)).expect("valid zones");
        assert_eq!(manifest.ui.field_zones.len(), 2);
        for (from, to) in [
            ("id = \"highlights\"", "id = \"details\""),
            ("id = \"highlights\"", "id = \"High lights\""),
            (
                "node = \"person-highlights\"",
                "node = \"person-highlights\"\ndefault = true",
            ),
            (
                "resource = \"platform.contacts.person\"\nlabel = \"Highlights\"",
                "resource = \"platform.other.thing\"\nlabel = \"Highlights\"",
            ),
            (
                "page = \"platform.contacts.person-detail\"\nnode = \"person-highlights\"",
                "page = \"platform.contacts.unknown\"\nnode = \"person-highlights\"",
            ),
            ("label = \"Highlights\"", "label = \"\""),
        ] {
            let changed = fixture.replacen(from, to, 1);
            assert_ne!(changed, fixture, "{from}");
            assert!(
                matches!(
                    Manifest::parse_toml(&base_manifest(&changed)),
                    Err(ManifestError::InvalidFieldZone { .. })
                ),
                "{from}"
            );
        }
    }

    #[test]
    fn storage_backends_default_to_postgres_and_reject_duplicates() {
        let legacy = Manifest::parse_toml(&base_manifest("")).expect("legacy manifest");
        assert!(legacy.supports_storage(super::StorageBackend::Postgres));
        assert!(!legacy.supports_storage(super::StorageBackend::Sqlite));
        let both = Manifest::parse_toml(&base_manifest(
            "[storage]\nbackends = [\"postgres\", \"sqlite\"]\n",
        ))
        .expect("declared backends");
        assert!(both.supports_storage(super::StorageBackend::Sqlite));
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(
                "[storage]\nbackends = [\"sqlite\", \"sqlite\"]\n"
            )),
            Err(ManifestError::InvalidStorage(_))
        ));
        assert!(
            Manifest::parse_toml(&base_manifest("[storage]\nbackends = [\"oracle\"]\n")).is_err()
        );
    }

    #[test]
    fn ui_metadata_files_are_relative_json_and_unique() {
        Manifest::parse_toml(&base_manifest(
            r#"
[[ui.resources]]
id = "platform.contacts.person"
path = "ui/resources/person.json"

[[ui.pages]]
id = "platform.contacts.person-form"
path = "ui/pages/person-form.json"
"#,
        ))
        .expect("bounded file references are accepted");

        let error = Manifest::parse_toml(&base_manifest(
            r#"
[[ui.pages]]
id = "platform.contacts.person-form"
path = "../outside.json"
"#,
        ))
        .expect_err("metadata cannot escape the plugin artifact");
        assert!(matches!(error, ManifestError::InvalidUiReference { .. }));
    }

    #[test]
    fn the_tracker_fixture_declares_two_objects() {
        let manifest = Manifest::parse_toml(include_str!(
            "../../../fixtures/plugins/tracker/plugin.toml"
        ))
        .expect("fixture parses");
        assert_eq!(manifest.objects.len(), 2);
        assert_eq!(manifest.objects[1].fields.len(), 3);
        assert_eq!(
            manifest.objects[1].fields[2].reference_object.as_deref(),
            Some("example.tracker:milestone")
        );
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&manifest).expect("json"))
                .expect("stored manifests read back");
        assert_eq!(round_trip.objects, manifest.objects);
    }

    fn objects_manifest(id: &str, objects: &str) -> Result<Manifest, ManifestError> {
        Manifest::parse_toml(&base_manifest(objects).replace("platform.contacts", id))
    }

    fn object_reason(result: Result<Manifest, ManifestError>) -> &'static str {
        match result {
            Err(ManifestError::InvalidObject { reason, .. })
            | Err(ManifestError::InvalidObjectField { reason, .. }) => reason,
            other => panic!("expected an object error, got {other:?}"),
        }
    }

    const TASK: &str = r#"
[[objects]]
name = "task"
label = "Task"
plural_label = "Tasks"
key_prefix = "tsk"
"#;

    #[test]
    fn declared_objects_are_validated_when_the_manifest_is_read() {
        let minimal = objects_manifest("example.work", TASK).expect("a minimal object");
        assert!(
            !minimal.objects[0].dormant,
            "objects are not dormant by default"
        );
        let dormant = objects_manifest("example.work", &format!("{TASK}dormant = true\n"))
            .expect("a dormant object (ADR 0035 G11)");
        assert!(dormant.objects[0].dormant);
        let stored = serde_json::to_value(&minimal).expect("json");
        assert!(
            stored["objects"][0].get("dormant").is_none(),
            "left out when false"
        );
        assert!(object_reason(objects_manifest("example.my-work", TASK)).contains("namespace"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &TASK.replace("tsk", "1sk")
        ))
        .contains("key_prefix"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &TASK.replace("tsk", "Tsk")
        ))
        .contains("key_prefix"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &TASK.replace("\"task\"", "\"Task\"")
        ))
        .contains("name"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &format!("{TASK}{}", TASK.replace("tsk", "tsl"))
        ))
        .contains("duplicate object name"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &format!("{TASK}{}", TASK.replace("\"task\"", "\"chore\""))
        ))
        .contains("duplicate key prefix"));
        let many: String = (0..21)
            .map(|index| {
                TASK.replace("\"task\"", &format!("\"task{index}\""))
                    .replace("tsk", &format!("t{index:02}"))
            })
            .collect();
        assert!(object_reason(objects_manifest("example.work", &many)).contains("at most 20"));
        // Unknown keys are refused rather than ignored.
        assert!(matches!(
            objects_manifest("example.work", &format!("{TASK}formula = \"x\"\n")),
            Err(ManifestError::Parse(_))
        ));
    }

    #[test]
    fn declared_fields_name_only_the_plugins_own_permissions() {
        let with_field = |permissions: &str| {
            format!(
                "[[permissions]]\nid = \"work.salary.read\"\ndescription = \"Read salaries\"\n\
                 {TASK}\n[[objects.fields]]\nname = \"salary\"\nlabel = \"Salary\"\n\
                 field_type = \"number\"\n{permissions}\n"
            )
        };
        let manifest = objects_manifest(
            "example.work",
            &with_field("read_permission = \"work.salary.read\""),
        )
        .expect("a declared read permission");
        assert_eq!(
            manifest.objects[0].fields[0].read_permission.as_deref(),
            Some("work.salary.read")
        );
        for undeclared in [
            "read_permission = \"objects.manage\"",
            "write_permission = \"work.salary.write\"",
        ] {
            assert!(
                object_reason(objects_manifest("example.work", &with_field(undeclared)))
                    .contains("declared by this plugin"),
                "{undeclared}"
            );
        }
    }

    #[test]
    fn only_a_lookup_to_its_own_object_takes_hierarchy() {
        let with_field = |field: &str| format!("{TASK}\n[[objects.fields]]\n{field}\n");
        let parent = objects_manifest(
            "example.work",
            &with_field(
                "name = \"parent\"\nlabel = \"Parent\"\nfield_type = \"lookup\"\nreference_object = \"example.work:task\"\nhierarchy = true",
            ),
        )
        .expect("a parent task (ADR 0045 E3)");
        assert!(parent.objects[0].fields[0].hierarchy);
        let depending = format!(
            "[dependencies.\"example.people\"]\nversion = \">=0.1.0\"\nreasons = [\"composition\"]\n{}",
            with_field(
                "name = \"person\"\nlabel = \"Person\"\nfield_type = \"lookup\"\nreference_object = \"example.people:person\"\nhierarchy = true"
            )
        );
        assert!(object_reason(objects_manifest("example.work", &depending)).contains("hierarchy"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"code\"\nlabel = \"Code\"\nfield_type = \"text\"\nhierarchy = true"
            )
        ))
        .contains("hierarchy"));
    }

    #[test]
    fn only_a_picklist_is_extensible() {
        let manifest = |field: &str| {
            objects_manifest(
                "example.work",
                &format!("{TASK}\n[[objects.fields]]\n{field}\n"),
            )
        };
        let declared = manifest(
            "name = \"kind\"\nlabel = \"Kind\"\nfield_type = \"picklist\"\nextensible = true\n\
             options = [{ value = \"home\", label = \"Home\" }]",
        )
        .expect("workspaces may add kinds (ADR 0045 E7)");
        assert!(declared.objects[0].fields[0].extensible);
        assert!(manifest(
            "name = \"note\"\nlabel = \"Note\"\nfield_type = \"text\"\nextensible = true"
        )
        .is_err());
        // The workspace's values start with `custom:`, so a plugin's never do.
        assert!(manifest(
            "name = \"kind\"\nlabel = \"Kind\"\nfield_type = \"picklist\"\n\
             options = [{ value = \"Custom:home\", label = \"Home\" }]",
        )
        .is_err());
        // Left out when unset, so stored manifests read and hash the same.
        let plain = manifest(
            "name = \"kind\"\nlabel = \"Kind\"\nfield_type = \"picklist\"\n\
             options = [{ value = \"home\", label = \"Home\" }]",
        )
        .expect("a closed picklist");
        let json = serde_json::to_value(&plain.objects[0].fields[0]).expect("serialise");
        assert!(json.get("extensible").is_none());
    }

    #[test]
    fn shown_for_names_an_earlier_picklist_and_its_values() {
        let kind = "name = \"kind\"\nlabel = \"Kind\"\nfield_type = \"picklist\"\n\
                    options = [{ value = \"home\", label = \"Home\" }, { value = \"business\", label = \"Business\" }]";
        let company = |shown_for: &str| {
            format!("name = \"company\"\nlabel = \"Company\"\nfield_type = \"text\"\nshown_for = {shown_for}")
        };
        let fields = |first: &str, second: &str| {
            format!("{TASK}\n[[objects.fields]]\n{first}\n[[objects.fields]]\n{second}\n")
        };
        let declared = objects_manifest(
            "example.work",
            &fields(
                kind,
                &company("{ field = \"kind\", values = [\"business\"] }"),
            ),
        )
        .expect("a company name for businesses (ADR 0045 E5)");
        assert_eq!(
            declared.objects[0].fields[1]
                .shown_for
                .as_ref()
                .map(|shown_for| shown_for.values.clone()),
            Some(vec!["business".to_owned()])
        );
        for (manifest, case) in [
            (
                fields(
                    &company("{ field = \"kind\", values = [\"business\"] }"),
                    kind,
                ),
                "declared after",
            ),
            (
                fields(kind, &company("{ field = \"kind\", values = [\"shop\"] }")),
                "unknown value",
            ),
            (
                fields(kind, &company("{ field = \"kind\", values = [] }")),
                "no value",
            ),
            (
                fields(
                    kind,
                    &company("{ field = \"kind\", values = [\"home\", \"home\"] }"),
                ),
                "repeated value",
            ),
        ] {
            assert!(
                object_reason(objects_manifest("example.work", &manifest)).contains("shown_for"),
                "{case}"
            );
        }
    }

    #[test]
    fn declared_fields_use_engine_types_and_known_targets() {
        let with_field = |field: &str| format!("{TASK}\n[[objects.fields]]\n{field}\n");
        objects_manifest(
            "example.work",
            &with_field(
                r#"name = "parent"
label = "Parent"
field_type = "lookup"
reference_object = "example.work:task"
delete_behaviour = "restrict""#,
            ),
        )
        .expect("a lookup to its own object");
        assert!(matches!(
            objects_manifest(
                "example.work",
                &with_field("name = \"total\"\nlabel = \"Total\"\nfield_type = \"formula\"")
            ),
            Err(ManifestError::Parse(_))
        ));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"owner\"\nlabel = \"Owner\"\nfield_type = \"lookup\"\nreference_object = \"custom:project\""
            )
        ))
        .contains("reference_object"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"person\"\nlabel = \"Person\"\nfield_type = \"lookup\"\nreference_object = \"example.people:person\""
            )
        ))
        .contains("depends on"));
        let depending = format!(
            "[dependencies.\"example.people\"]\nversion = \">=0.1.0\"\nreasons = [\"composition\"]\n{}",
            with_field(
                "name = \"about\"\nlabel = \"About\"\nfield_type = \"related_to\"\nreference_objects = [\"example.people:person\", \"example.work:task\"]"
            )
        );
        objects_manifest("example.work", &depending).expect("a dependency's object");
        // A plugin's related-to field may start with no targets: the
        // workspace's administrators choose them (ADR 0033 §2).
        objects_manifest(
            "example.work",
            &with_field("name = \"about\"\nlabel = \"About\"\nfield_type = \"related_to\""),
        )
        .expect("an empty allowlist");
        let eleven = (0..11)
            .map(|index| format!("\"example.work:t{index}\""))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(&format!(
                "name = \"about\"\nlabel = \"About\"\nfield_type = \"related_to\"\nreference_objects = [{eleven}]"
            ))
        ))
        .contains("at most 10"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field("name = \"stage\"\nlabel = \"Stage\"\nfield_type = \"picklist\"")
        ))
        .contains("options"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"done\"\nlabel = \"Done\"\nfield_type = \"boolean\"\nunique = true"
            )
        ))
        .contains("unique"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"note\"\nlabel = \"Note\"\nfield_type = \"text\"\nmax_length = 300"
            )
        ))
        .contains("max_length"));
        // Email fields may allow up to 320 characters (ADR 0035 G8).
        objects_manifest(
            "example.work",
            &with_field(
                "name = \"email\"\nlabel = \"Email\"\nfield_type = \"email\"\nmax_length = 320",
            ),
        )
        .expect("an email field of up to 320 characters");
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"email\"\nlabel = \"Email\"\nfield_type = \"email\"\nmax_length = 321"
            )
        ))
        .contains("320"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &with_field(
                "name = \"phone\"\nlabel = \"Phone\"\nfield_type = \"phone\"\nmax_length = 40"
            )
        ))
        .contains("max_length"));
        assert!(object_reason(objects_manifest(
            "example.work",
            &format!(
                "{}[[objects.fields]]\nname = \"note\"\nlabel = \"Again\"\nfield_type = \"text\"\n",
                with_field("name = \"note\"\nlabel = \"Note\"\nfield_type = \"text\"")
            )
        ))
        .contains("duplicate field name"));
    }

    #[test]
    fn the_activities_plugin_declares_tasks_events_and_log_a_call() {
        let manifest =
            Manifest::parse_toml(include_str!("../../../plugins/activities/plugin.toml"))
                .expect("the Activities manifest parses");
        assert_eq!(manifest.id, "platform.activities");
        assert!(manifest.dependencies.is_empty(), "it needs no other plugin");
        assert_eq!(
            manifest
                .optional_dependencies
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["platform.contacts", "platform.sales"]
        );
        assert_eq!(
            manifest.supply_chain.distribution,
            Some(PluginDistribution::CoreOob)
        );
        let names: Vec<_> = manifest.objects.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["task", "event"]);
        let task = &manifest.objects[0];
        assert_eq!(task.key_prefix, "tsk");
        assert_eq!(task.name_label.as_deref(), Some("Subject"));
        for object in &manifest.objects {
            for field in ["related_to", "who"] {
                let declared = object
                    .fields
                    .iter()
                    .find(|declared| declared.name == field)
                    .expect("related-to field");
                assert_eq!(declared.field_type, ObjectFieldType::RelatedTo);
                // Administrators choose the targets; Sales' objects join
                // once Sales is enabled (ADR 0035 G18), and Contacts' once
                // they are engine objects (ADR 0035 §7).
                let expected: &[&str] = if field == "who" {
                    &["platform.sales:lead", "platform.contacts:person"]
                } else {
                    &[
                        "platform.sales:opportunity",
                        "platform.contacts:person",
                        "platform.contacts:organisation",
                    ]
                };
                assert_eq!(declared.reference_objects, expected);
            }
        }
        let status = task
            .fields
            .iter()
            .find(|field| field.name == "status")
            .expect("status");
        assert_eq!(
            status
                .options
                .iter()
                .map(|option| (option.value.as_str(), option.default))
                .collect::<Vec<_>>(),
            [("open", true), ("completed", false)]
        );
        assert_eq!(task.related_actions.len(), 1);
        let log_a_call = &task.related_actions[0];
        assert_eq!(log_a_call.field, "related_to");
        assert_eq!(log_a_call.name, "log_a_call");
        assert_eq!(log_a_call.label, "Log a call");
        assert_eq!(
            log_a_call.fields,
            ["name", "platform.activities:description"]
        );
        assert_eq!(
            log_a_call.presets.get("platform.activities:type"),
            Some(&serde_json::json!("call"))
        );
        assert_eq!(
            log_a_call.presets.get("platform.activities:status"),
            Some(&serde_json::json!("completed"))
        );
        let event = &manifest.objects[1];
        assert!(event.related_actions.is_empty());
        let start = event
            .fields
            .iter()
            .find(|field| field.name == "starts_at")
            .expect("start");
        assert!(start.required);
        assert_eq!(start.field_type, ObjectFieldType::DateTime);
        // Both appear on the Activity timeline (ADR 0033 §4).
        let task_timeline = task.timeline.as_ref().expect("task timeline");
        assert_eq!(task_timeline.through, ["related_to", "who"]);
        assert_eq!(task_timeline.date, "due_date");
        assert_eq!(
            task_timeline.open,
            Some(TimelineOpenDecl::Field {
                field: "status".into(),
                equals: "open".into()
            })
        );
        let event_timeline = event.timeline.as_ref().expect("event timeline");
        assert_eq!(event_timeline.through, ["related_to", "who"]);
        assert_eq!(event_timeline.date, "starts_at");
        assert_eq!(
            event_timeline.open,
            Some(TimelineOpenDecl::Keyword(TimelineOpenKeyword::Upcoming))
        );
        // Stored manifests are JSON and read back unchanged.
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&manifest).expect("json"))
                .expect("stored manifests read back");
        assert_eq!(round_trip.objects, manifest.objects);
    }

    #[test]
    fn the_sales_plugin_declares_leads_and_opportunities_on_paths() {
        use crate::objects::ObjectOptionOutcome::{Negative, Open, Positive};
        let manifest = Manifest::parse_toml(include_str!("../../../plugins/sales/plugin.toml"))
            .expect("the Sales manifest parses");
        assert_eq!(manifest.id, "platform.sales");
        assert_eq!(
            manifest.supply_chain.distribution,
            Some(PluginDistribution::CoreOob)
        );
        let names: Vec<_> = manifest.objects.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["lead", "opportunity"]);
        let (lead, opportunity) = (&manifest.objects[0], &manifest.objects[1]);
        assert_eq!(lead.key_prefix, "led");
        assert_eq!(opportunity.key_prefix, "opp");
        // Each object's path is a single-value picklist with closing values
        // (ADR 0037 §1).
        assert_eq!(lead.path_field.as_deref(), Some("status"));
        assert_eq!(opportunity.path_field.as_deref(), Some("stage"));
        let options = |object: &crate::objects::ObjectDecl, name: &str| {
            object
                .fields
                .iter()
                .find(|field| field.name == name)
                .expect("path field")
                .options
                .iter()
                .map(|option| (option.value.clone(), option.outcome, option.weight))
                .collect::<Vec<_>>()
        };
        let status = options(lead, "status");
        assert_eq!(status.first().map(|o| o.0.as_str()), Some("new"));
        assert!(status.contains(&("qualified".into(), Positive, None)));
        assert!(status.contains(&("unqualified".into(), Negative, None)));
        assert_eq!(
            options(opportunity, "stage"),
            [
                ("prospecting".into(), Open, Some(10)),
                ("qualification".into(), Open, Some(20)),
                ("needs_analysis".into(), Open, Some(40)),
                ("proposal".into(), Open, Some(60)),
                ("negotiation".into(), Open, Some(80)),
                ("closed_won".into(), Positive, Some(100)),
                ("closed_lost".into(), Negative, Some(0)),
            ]
        );
        let close_date = opportunity
            .fields
            .iter()
            .find(|field| field.name == "close_date")
            .expect("close date");
        assert!(close_date.required);
        assert_eq!(close_date.field_type, ObjectFieldType::Date);
        // Its reports (ADR 0037 §5).
        assert_eq!(
            manifest
                .reports
                .iter()
                .map(|report| report.name.as_str())
                .collect::<Vec<_>>(),
            [
                "open_pipeline_by_stage",
                "open_pipeline_by_forecast_category",
                "won_this_year",
                "leads_by_source"
            ]
        );
        // Its app (ADR 0041 §6): leads, opportunities, the board and reports.
        assert_eq!(manifest.apps.len(), 1);
        let app = &manifest.apps[0];
        assert_eq!(
            (app.name.as_str(), app.label.as_str(), app.icon.as_str()),
            ("sales", "Sales", "sales")
        );
        assert_eq!(
            app.items
                .iter()
                .filter_map(|item| item.resolve(&manifest.id))
                .collect::<Vec<_>>(),
            [
                crate::AppItem::Object {
                    api_name: "platform.sales:lead".into(),
                    view: None
                },
                crate::AppItem::Object {
                    api_name: "platform.sales:opportunity".into(),
                    view: None
                },
                crate::AppItem::Object {
                    api_name: "platform.sales:opportunity".into(),
                    view: Some(crate::AppViewDecl::Board)
                },
                crate::AppItem::Report {
                    plugin: "platform.sales".into(),
                    name: "open_pipeline_by_stage".into()
                },
                crate::AppItem::ReportsPage,
            ]
        );
        // Probability follows the stage through a starting automation.
        assert!(lead.automations.is_empty());
        let [probability] = opportunity.automations.as_slice() else {
            panic!("one starting automation");
        };
        assert_eq!(probability.name, "probability_from_stage");
        assert_eq!(
            probability.trigger,
            crate::objects::ObjectAutomationTrigger::CreateOrUpdate
        );
        assert_eq!(probability.set.len(), 1);
        assert_eq!(probability.set[0].field, "probability");
        assert_eq!(
            probability.set[0].formula,
            "PICKLISTWEIGHT(platform.sales:stage)"
        );
        // Stored manifests are JSON and read back unchanged.
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&manifest).expect("json"))
                .expect("stored manifests read back");
        assert_eq!(round_trip.objects, manifest.objects);
    }

    #[test]
    fn the_field_service_plugin_declares_requests_jobs_visits_and_checklists() {
        use crate::objects::ObjectOptionOutcome::{Negative, Open, Positive};
        use crate::objects::{ObjectDataClassification, ObjectDeleteBehaviour, ObjectSharingDecl};
        let manifest =
            Manifest::parse_toml(include_str!("../../../plugins/field-service/plugin.toml"))
                .expect("the Field Service manifest parses");
        assert_eq!(manifest.id, "platform.fieldservice");
        assert_eq!(
            manifest.supply_chain.distribution,
            Some(PluginDistribution::CoreOob)
        );
        // Contacts is optional: the request's customer waits for a
        // workspace's people and organisations to be in service.
        assert!(manifest.dependencies.is_empty());
        assert!(manifest
            .optional_dependencies
            .contains_key("platform.contacts"));
        let names: Vec<_> = manifest.objects.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["request", "job", "visit", "checklist_item"]);
        let object = |name: &str| {
            manifest
                .objects
                .iter()
                .find(|object| object.name == name)
                .expect("object")
        };
        let field = |object_name: &str, name: &str| {
            object(object_name)
                .fields
                .iter()
                .find(|field| field.name == name)
                .expect("field")
        };
        let expectations = [
            ("request", "req", ObjectSharingDecl::Read, Some("status")),
            ("job", "job", ObjectSharingDecl::Read, Some("status")),
            ("visit", "vis", ObjectSharingDecl::Private, Some("status")),
            ("checklist_item", "chk", ObjectSharingDecl::Private, None),
        ];
        for (name, prefix, sharing, path) in expectations {
            let declared = object(name);
            assert_eq!(declared.key_prefix, prefix);
            assert_eq!(declared.sharing_model, Some(sharing), "{name}");
            assert_eq!(declared.path_field.as_deref(), path, "{name}");
            assert_eq!(declared.track_history, Some(true), "{name}");
            // Only visits are scheduled (ADR 0041 §4).
            let calendar = (name == "visit").then_some(("scheduled_start", "scheduled_end"));
            assert_eq!(
                declared
                    .calendar_start
                    .as_deref()
                    .zip(declared.calendar_end.as_deref()),
                calendar,
                "{name}"
            );
        }
        let path = |name: &str| {
            field(name, "status")
                .options
                .iter()
                .map(|option| (option.value.clone(), option.outcome))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            path("request"),
            [
                ("new".into(), Open),
                ("assessing".into(), Open),
                ("converted".into(), Positive),
                ("declined".into(), Negative),
            ]
        );
        assert_eq!(
            path("job"),
            [
                ("unscheduled".into(), Open),
                ("scheduled".into(), Open),
                ("in_progress".into(), Open),
                ("done".into(), Positive),
                ("cancelled".into(), Negative),
            ]
        );
        assert_eq!(
            path("visit"),
            [
                ("scheduled".into(), Open),
                ("on_the_way".into(), Open),
                ("in_progress".into(), Open),
                ("done".into(), Positive),
                ("cancelled".into(), Negative),
            ]
        );
        // A visit belongs to a job and is placed on the calendar by its start.
        let job = field("visit", "job");
        assert_eq!(job.field_type, ObjectFieldType::Lookup);
        assert!(job.required);
        assert_eq!(job.delete_behaviour, Some(ObjectDeleteBehaviour::Restrict));
        let start = field("visit", "scheduled_start");
        assert_eq!(start.field_type, ObjectFieldType::DateTime);
        assert!(start.required && start.indexed);
        assert_eq!(
            field("checklist_item", "visit").reference_object.as_deref(),
            Some("platform.fieldservice:visit")
        );
        // Interim, until ADR 0045's accounts and contacts: a request's
        // customer is one of Contacts' people or organisations.
        let customer = field("request", "customer");
        assert_eq!(customer.field_type, ObjectFieldType::RelatedTo);
        assert_eq!(
            customer.reference_objects,
            ["platform.contacts:person", "platform.contacts:organisation"]
        );
        let step = &manifest.guided_creates[0].steps[0];
        assert_eq!(step.name, "customer");
        assert_eq!(step.objects, customer.reference_objects);
        assert_eq!(
            step.sets.get("customer").map(String::as_str),
            Some("@{customer.id}")
        );
        assert_eq!(step.fallback_fields, ["client_name", "client_phone"]);
        // Client details, addresses and the notes written about the work
        // are personal data (ADR 0041 §13).
        for (object, name) in [
            ("request", "client_name"),
            ("request", "client_phone"),
            ("request", "address"),
            ("job", "client_name"),
            ("job", "client_phone"),
            ("job", "site_address"),
            ("job", "instructions"),
            ("visit", "address"),
            ("visit", "completion_notes"),
        ] {
            let declared = field(object, name);
            assert_eq!(
                declared.data_classification,
                Some(ObjectDataClassification::Personal),
                "{object}.{name}"
            );
            assert!(declared.purpose.is_some(), "{object}.{name}");
        }
        assert_eq!(
            field("job", "site_address").field_type,
            ObjectFieldType::Address
        );
        assert_eq!(
            manifest
                .reports
                .iter()
                .map(|report| report.name.as_str())
                .collect::<Vec<_>>(),
            [
                "visits_by_status_this_week",
                "jobs_done_this_month",
                "requests_by_source",
                "unscheduled_jobs"
            ]
        );
        let automations = |name: &str| {
            object(name)
                .automations
                .iter()
                .map(|automation| (automation.name.as_str(), automation.set[0].field.as_str()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            automations("request"),
            [("converted_at_on_convert", "converted_at")]
        );
        assert_eq!(
            automations("job"),
            [("completed_at_on_done", "completed_at")]
        );
        assert_eq!(
            automations("visit"),
            [
                ("set_off_at_on_the_way", "set_off_at"),
                ("started_at_on_start", "started_at"),
                ("finished_at_on_done", "finished_at")
            ]
        );
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&manifest).expect("json"))
                .expect("stored manifests read back");
        assert_eq!(round_trip.objects, manifest.objects);
    }

    #[test]
    fn objects_declare_the_resource_they_serve() {
        let manifest = |resource: &str| {
            objects_manifest(
                "example.work",
                &format!("{TASK}resource = \"{resource}\"\n"),
            )
        };
        let parsed = manifest("example.work.task").expect("a resource (ADR 0035 G6)");
        assert_eq!(
            parsed.objects[0].resource.as_deref(),
            Some("example.work.task")
        );
        for refused in [
            "example.other.task",
            "example.work",
            "example.work.",
            "example.work.Task",
        ] {
            assert!(
                object_reason(manifest(refused)).contains("resource"),
                "{refused}"
            );
        }
        let two = objects_manifest(
            "example.work",
            &format!(
                "{TASK}resource = \"example.work.task\"\n\n[[objects]]\nname = \"chore\"\nlabel = \"Chore\"\nplural_label = \"Chores\"\nkey_prefix = \"chr\"\nresource = \"example.work.task\"\n"
            ),
        );
        assert!(object_reason(two).contains("same resource"));
        let stored = serde_json::to_value(objects_manifest("example.work", TASK).expect("plain"))
            .expect("json");
        assert!(
            stored["objects"][0].get("resource").is_none(),
            "left out when unset"
        );
    }

    #[test]
    fn address_fields_may_be_declared_searchable_but_not_unique() {
        let declared = |extra: &str| {
            objects_manifest(
                "example.work",
                &format!("{TASK}\n[[objects.fields]]\nname = \"site\"\nlabel = \"Site\"\nfield_type = \"address\"\n{extra}"),
            )
        };
        let parsed = declared("searchable = true\n").expect("an address (ADR 0041)");
        let site = &parsed.objects[0].fields[0];
        assert_eq!(site.field_type, ObjectFieldType::Address);
        assert_eq!(site.field_type.as_str(), "address");
        assert!(declared("unique = true\n").is_err());
        assert!(declared("max_length = 20\n").is_err());
    }

    #[test]
    fn text_list_fields_may_be_declared() {
        let parsed = objects_manifest(
            "example.work",
            &format!("{TASK}\n[[objects.fields]]\nname = \"labels\"\nlabel = \"Labels\"\nfield_type = \"text_list\"\n"),
        )
        .expect("a text list (ADR 0035 G7)");
        let labels = &parsed.objects[0].fields[0];
        assert_eq!(labels.field_type, ObjectFieldType::TextList);
        assert_eq!(labels.field_type.as_str(), "text_list");
    }

    #[test]
    fn field_governance_is_validated_when_the_manifest_is_read() {
        let manifest = |declared: &str| {
            objects_manifest(
                "example.work",
                &format!("{TASK}\n[[objects.fields]]\nname = \"notes\"\nlabel = \"Notes\"\nfield_type = \"text\"\n{declared}\n"),
            )
        };
        let parsed = manifest(
            "data_classification = \"sensitive\"\npurpose = \"Care\"\nretention_days = 90\nencrypted = true",
        )
        .expect("consistent declarations (ADR 0035 G9)");
        let notes = &parsed.objects[0].fields[0];
        assert_eq!(
            notes.data_classification,
            Some(crate::objects::ObjectDataClassification::Sensitive)
        );
        assert_eq!(notes.retention_days, Some(90));
        manifest("data_classification = \"public\"").expect("public needs no purpose");
        manifest("").expect("unclassified");
        let refused = |declared: &str| object_reason(manifest(declared));
        assert!(refused("data_classification = \"personal\"").contains("purpose"));
        assert!(
            refused("data_classification = \"sensitive\"\npurpose = \"Care\"")
                .contains("encrypted")
        );
        assert!(refused("purpose = \"  \"").contains("purpose"));
        assert!(refused("retention_days = 0").contains("retention"));
        assert!(manifest("data_classification = \"secret\"").is_err());
    }

    #[test]
    fn optional_dependencies_allow_naming_their_objects_in_allowlists() {
        let field = |field_type: &str, target: &str| {
            let reference = if field_type == "lookup" {
                format!("reference_object = \"{target}\"")
            } else {
                format!("reference_objects = [\"{target}\"]")
            };
            format!("{TASK}\n[[objects.fields]]\nname = \"about\"\nlabel = \"About\"\nfield_type = \"{field_type}\"\n{reference}\n")
        };
        let optional = "[optional_dependencies.\"example.crm\"]\nversion = \">=0.1.0\"\n";
        let manifest = |objects: String, extra: &str| {
            objects_manifest("example.work", &format!("{extra}{objects}"))
        };
        manifest(field("related_to", "example.crm:deal"), optional)
            .expect("a related-to field may name an optional dependency's object");
        assert!(
            object_reason(manifest(field("related_to", "example.crm:deal"), ""))
                .contains("related-to targets")
        );
        assert!(
            object_reason(manifest(field("lookup", "example.crm:deal"), optional))
                .contains("lookup")
        );
        // Neither the plugin itself nor one of its dependencies.
        assert!(object_reason(manifest(
            TASK.to_owned(),
            "[optional_dependencies.\"example.work\"]\nversion = \">=0.1.0\"\n"
        ))
        .contains("optional dependency"));
        let stored = serde_json::to_value(
            manifest(field("related_to", "example.crm:deal"), optional).expect("manifest"),
        )
        .expect("json");
        assert!(stored["optional_dependencies"]["example.crm"].is_object());
    }

    #[test]
    fn composed_names_are_validated_when_the_manifest_is_read() {
        let manifest = |name_from: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    "{TASK}name_from = {name_from}\n\n[[objects.fields]]\nname = \"first\"\nlabel = \"First\"\nfield_type = \"text\"\n\n[[objects.fields]]\nname = \"last\"\nlabel = \"Last\"\nfield_type = \"text\"\n\n[[objects.fields]]\nname = \"age\"\nlabel = \"Age\"\nfield_type = \"number\"\n"
                ),
            )
        };
        let parsed = manifest("{ fields = [\"first\", \"last\"] }").expect("a composed name");
        let declared = parsed.objects[0].name_from.as_ref().expect("name_from");
        assert_eq!(declared.separator, " ", "a space by default");
        manifest("{ fields = [\"last\", \"first\"], separator = \", \" }").expect("a separator");
        let refused = |name_from: &str| object_reason(manifest(name_from));
        assert!(refused("{ fields = [\"first\"] }").contains("two or three"));
        assert!(refused("{ fields = [\"first\", \"age\"] }").contains("text fields"));
        assert!(refused("{ fields = [\"first\", \"nope\"] }").contains("text fields"));
        assert!(refused("{ fields = [\"first\", \"first\"] }").contains("once"));
        assert!(
            refused("{ fields = [\"first\", \"last\"], separator = \"------\" }")
                .contains("separator")
        );
        assert!(manifest("{ fields = [\"first\", \"last\"], other = 1 }").is_err());
        // A protected field cannot make the name every reader sees.
        let protected = objects_manifest(
            "example.work",
            &format!(
                "{TASK}name_from = {{ fields = [\"first\", \"last\"] }}\n\n[[objects.fields]]\nname = \"first\"\nlabel = \"First\"\nfield_type = \"text\"\n\n[[objects.fields]]\nname = \"last\"\nlabel = \"Last\"\nfield_type = \"text\"\nread_permission = \"example.work.private.read\"\n\n[[permissions]]\nid = \"example.work.private.read\"\ndescription = \"Read private names\"\n"
            ),
        );
        assert!(object_reason(protected).contains("read permission"));
    }

    #[test]
    fn numbered_names_are_validated_when_the_manifest_is_read() {
        let manifest = |name_auto: &str| {
            objects_manifest("example.work", &format!("{TASK}name_auto = {name_auto}\n"))
        };
        let parsed = manifest("{ prefix = \"T-\", digits = 6 }").expect("valid");
        let declared = parsed.objects[0].name_auto.as_ref().expect("name_auto");
        assert_eq!((declared.prefix.as_str(), declared.digits), ("T-", 6));
        assert!(
            manifest("{ digits = 4 }").is_ok(),
            "the prefix may be left out"
        );
        for refused in [
            "{ prefix = \"T-\", digits = 0 }",
            "{ prefix = \"T-\", digits = 11 }",
            "{ prefix = \"ELEVEN-CHAR\", digits = 4 }",
            "{ prefix = \"T~\", digits = 4 }",
            "{ prefix = \" T\", digits = 4 }",
        ] {
            assert!(
                object_reason(manifest(refused)).contains("name_auto"),
                "{refused}"
            );
        }
        assert!(
            manifest("{ prefix = \"T-\" }").is_err(),
            "digits is required"
        );
        let both = objects_manifest(
            "example.work",
            &format!(
                "{TASK}name_auto = {{ digits = 4 }}\nname_from = {{ fields = [\"first\", \"last\"] }}\n\n[[objects.fields]]\nname = \"first\"\nlabel = \"First\"\nfield_type = \"text\"\n\n[[objects.fields]]\nname = \"last\"\nlabel = \"Last\"\nfield_type = \"text\"\n"
            ),
        );
        assert!(object_reason(both).contains("not both"));
    }

    #[test]
    fn reports_are_validated_when_the_manifest_is_read() {
        let manifest = |report: &str| {
            objects_manifest("example.work", &format!("{TASK}\n[[reports]]\n{report}\n"))
        };
        let valid = r#"name = "tasks_by_owner"
label = "Tasks by owner"
query = "SELECT owner, COUNT() tasks FROM example.work:task GROUP BY owner"
chart = "bar"
label_column = "owner"
value_column = "tasks""#;
        let parsed = manifest(valid).expect("a valid report");
        assert_eq!(parsed.reports[0].chart, crate::ReportChartDecl::Bar);
        let refused = |change: &str| match manifest(change) {
            Err(ManifestError::InvalidReport { reason, .. }) => reason,
            other => panic!("expected a report error, got {other:?}"),
        };
        assert!(refused(&valid.replace("\"tasks_by_owner\"", "\"Tasks\"")).contains("name"));
        assert!(
            refused(&valid.replace("label = \"Tasks by owner\"", "label = \" \""))
                .contains("label")
        );
        assert!(refused(&valid.replace(
            "query = \"SELECT owner, COUNT() tasks FROM example.work:task GROUP BY owner\"",
            "query = \"\""
        ))
        .contains("query"));
        assert!(refused(&valid.replace("label_column = \"owner\"\n", "")).contains("label_column"));
        assert!(
            refused(&valid.replace("chart = \"bar\"", "chart = \"metric\"")).contains("metric")
        );
        assert!(refused(&valid.replace("chart = \"bar\"", "chart = \"table\"")).contains("table"));
        assert!(manifest(&valid.replace("chart = \"bar\"", "chart = \"radar\"")).is_err());
        assert!(manifest(&format!("{valid}\nfoo = 1")).is_err());
        let twice = objects_manifest(
            "example.work",
            &format!("{TASK}\n[[reports]]\n{valid}\n\n[[reports]]\n{valid}\n"),
        );
        assert!(matches!(
            twice,
            Err(ManifestError::InvalidReport { reason, .. }) if reason.contains("duplicate")
        ));
    }

    #[test]
    fn apps_are_validated_when_the_manifest_is_read() {
        const WORK: &str = r#"
[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open", default = true }]

[[objects.fields]]
name = "due"
label = "Due"
field_type = "date"
indexed = true

[[reports]]
name = "open_tasks"
label = "Open tasks"
query = "SELECT COUNT() tasks FROM example.work:task"
chart = "metric"
value_column = "tasks"
"#;
        let manifest = |app: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    "{TASK}{WORK}\n[dependencies.\"example.crm\"]\nversion = \">=0.1.0\"\n\n[[apps]]\n{app}\n"
                ),
            )
        };
        let valid = r#"name = "work"
label = "Work"
description = "Tasks and their reports"
icon = "tasks"
items = [
  { object = "task" },
  { object = "task", view = "board" },
  { object = "task", view = "calendar" },
  { object = "example.crm:account" },
  { report = "open_tasks" },
  { page = "reports" },
]"#;
        let parsed = manifest(valid).expect("a valid app");
        assert_eq!(parsed.apps[0].items.len(), 6);
        assert_eq!(
            parsed.apps[0].items[3].resolve("example.work"),
            Some(crate::AppItem::Object {
                api_name: "example.crm:account".into(),
                view: None
            })
        );
        let refused = |change: &str| match manifest(change) {
            Err(ManifestError::InvalidApp { reason, .. }) => reason,
            other => panic!("expected an app error, got {other:?}"),
        };
        let swap = |from: &str, to: &str| valid.replace(from, to);
        assert!(refused(&swap("\"work\"", "\"Work\"")).contains("name"));
        assert!(refused(&swap("label = \"Work\"", "label = \" \"")).contains("label"));
        let long = format!("label = \"{}\"", "w".repeat(81));
        assert!(refused(&swap("label = \"Work\"", &long)).contains("label"));
        assert!(refused(&swap("\"tasks\"", "\"<svg>\"")).contains("icon"));
        // Its place among the workspace's apps, optional and bounded.
        assert_eq!(parsed.apps[0].order, None);
        for (order, kept) in [("1", 1), ("1000", 1000)] {
            let placed = manifest(&format!("{valid}\norder = {order}")).expect("a valid order");
            assert_eq!(placed.apps[0].order, Some(kept));
        }
        for order in ["0", "1001"] {
            assert!(refused(&format!("{valid}\norder = {order}")).contains("order"));
        }
        assert!(manifest(&format!("{valid}\norder = -1")).is_err());
        assert!(manifest(&format!("{valid}\norder = \"first\"")).is_err());
        // Only the plugin's own objects and reports, or a dependency's.
        assert!(refused(&swap("\"task\" }", "\"project\" }")).contains("does not declare"));
        assert!(
            refused(&swap("example.crm:account", "example.other:account")).contains("dependencies")
        );
        assert!(refused(&swap("\"open_tasks\"", "\"closed_tasks\"")).contains("report"));
        // Exactly one target, and a view only with an object.
        let reports_page = "{ page = \"reports\" }";
        for wrong in [
            "{ page = \"reports\", view = \"board\" }",
            "{ object = \"task\", report = \"open_tasks\" }",
            "{ }",
        ] {
            assert!(refused(&swap(reports_page, wrong)).contains("exactly one"));
        }
        assert!(manifest(&swap(reports_page, "{ page = \"settings\" }")).is_err());
        assert!(manifest(&swap("view = \"board\"", "view = \"map\"")).is_err());
        assert!(manifest(&format!("{valid}\nfoo = 1")).is_err());
        // Duplicates, and limits.
        assert!(refused(&swap(reports_page, "{ object = \"task\" }")).contains("duplicate"));
        let twice = objects_manifest(
            "example.work",
            &format!("{TASK}{WORK}\n[[apps]]\n{valid}\n\n[[apps]]\n{valid}\n")
                .replace("example.crm:account", "task\", view = \"list"),
        );
        assert!(matches!(
            twice,
            Err(ManifestError::InvalidApp { reason, .. }) if reason.contains("duplicate")
        ));
        let items = vec![reports_page; 31].join(", ");
        let header = "name = \"work\"\nlabel = \"Work\"\nicon = \"tasks\"\n";
        assert!(refused(&format!("{header}items = [{items}]")).contains("30"));
        assert!(refused(&format!("{header}items = []")).contains("30"));
        let apps = (0..5)
            .map(|index| {
                format!("[[apps]]\nname = \"work_{index}\"\nlabel = \"Work\"\nicon = \"tasks\"\nitems = [{{ object = \"task\" }}]\n")
            })
            .collect::<String>();
        assert!(matches!(
            objects_manifest("example.work", &format!("{TASK}{WORK}\n{apps}")),
            Err(ManifestError::InvalidApp { reason, .. }) if reason.contains("at most 4")
        ));
        // A view must suit the plugin's own object.
        let viewing = |view: &str| {
            objects_manifest(
                "example.work",
                &format!("{TASK}\n[[apps]]\n{header}items = [{{ object = \"task\", view = \"{view}\" }}]\n"),
            )
        };
        assert!(
            matches!(viewing("board"), Err(ManifestError::InvalidApp { reason, .. }) if reason.contains("picklist"))
        );
        assert!(
            matches!(viewing("calendar"), Err(ManifestError::InvalidApp { reason, .. }) if reason.contains("date"))
        );
        assert!(viewing("list").is_ok());
        // Left out of the stored manifest when there are none.
        assert!(serde_json::to_value(&parsed.apps[0])
            .expect("json")
            .get("order")
            .is_none());
        let none = objects_manifest("example.work", TASK).expect("no apps");
        assert!(serde_json::to_value(&none)
            .expect("json")
            .get("apps")
            .is_none());
    }

    #[test]
    fn an_optional_record_can_be_made_after_the_record_and_point_at_it() {
        const OBJECTS: &str = r#"
[dependencies."example.crm"]
version = ">=0.1.0"

[[objects]]
name = "job"
label = "Job"
plural_label = "Jobs"
key_prefix = "job"

[[objects.fields]]
name = "description"
label = "Description"
field_type = "long_text"

[[objects]]
name = "visit"
label = "Visit"
plural_label = "Visits"
key_prefix = "vis"

[[objects.fields]]
name = "job"
label = "Job"
field_type = "lookup"
reference_object = "example.work:job"

[[objects.fields]]
name = "starts"
label = "Starts"
field_type = "date_time"

[[objects.fields]]
name = "notes"
label = "Notes"
field_type = "text"
"#;
        const GUIDED: &str = r#"
[[guided_creates]]
name = "new_job"
label = "New job"
object = "job"

[[guided_creates.steps]]
name = "work"
kind = "fields"
title = "What's needed?"
fields = ["name", "description"]

[[guided_creates.steps]]
name = "first_visit"
kind = "optional_record"
title = "Book the first visit?"
object = "visit"
main_field = "job"
fields = ["starts"]
"#;
        let manifest =
            |guided: &str| objects_manifest("example.work", &format!("{OBJECTS}{guided}"));
        let parsed = manifest(GUIDED).expect("a visit linked to the job being made");
        assert_eq!(
            parsed.guided_creates[0].steps[1].main_field.as_deref(),
            Some("job")
        );
        let refused = |guided: &str| match manifest(guided) {
            Err(ManifestError::InvalidGuidedCreate { reason, .. }) => reason,
            other => panic!("expected a guided create error, got {other:?}"),
        };
        let swap = |from: &str, to: &str| {
            assert!(GUIDED.contains(from), "{from}");
            GUIDED.replacen(from, to, 1)
        };
        // The plugin's own object needs the link; without it, an optional
        // record is an optional dependency's.
        assert!(refused(&swap("main_field = \"job\"\n", "")).contains("links its own"));
        // The link is a lookup to the record being made.
        assert!(
            refused(&swap("main_field = \"job\"", "main_field = \"notes\""))
                .contains("lookup to the record being made")
        );
        assert!(
            refused(&swap("main_field = \"job\"", "main_field = \"customer\""))
                .contains("does not declare")
        );
        // The step sets it; it does not ask for it, nor set anything else.
        assert!(refused(&swap(
            "fields = [\"starts\"]",
            "fields = [\"starts\", \"job\"]"
        ))
        .contains("does not ask"));
        assert!(refused(&swap(
            "fields = [\"starts\"]",
            "fields = [\"starts\"]\nsets = { description = \"@{first_visit.id}\" }"
        ))
        .contains("sets none"));
        // Only an optional record takes one.
        assert!(refused(&swap(
            "fields = [\"name\", \"description\"]",
            "fields = [\"name\", \"description\"]\nmain_field = \"job\""
        ))
        .contains("kind does not take"));
        // A dependency cannot point at this plugin's objects.
        assert!(
            refused(&swap("object = \"visit\"", "object = \"example.crm:task\""))
                .contains("lookup to the record being made")
        );
    }

    #[test]
    fn guided_creates_are_validated_when_the_manifest_is_read() {
        const JOB: &str = r#"
[dependencies."example.crm"]
version = ">=0.1.0"

[[objects]]
name = "job"
label = "Job"
plural_label = "Jobs"
key_prefix = "job"

[[objects.fields]]
name = "client_name"
label = "Client name"
field_type = "text"

[[objects.fields]]
name = "client_phone"
label = "Client phone"
field_type = "phone"

[[objects.fields]]
name = "address"
label = "Address"
field_type = "address"

[[objects.fields]]
name = "description"
label = "Description"
field_type = "long_text"

[[objects.fields]]
name = "account"
label = "Account"
field_type = "lookup"
reference_object = "example.crm:account"

[[objects.fields]]
name = "reported_by"
label = "Reported by"
field_type = "lookup"
reference_object = "example.crm:contact"

[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "example.crm:site"
"#;
        const GUIDED: &str = r#"
[[guided_creates]]
name = "new_job"
label = "New job"
object = "job"

[[guided_creates.steps]]
name = "customer"
kind = "pick_or_create"
title = "Who is the customer?"
objects = ["example.crm:account", "example.crm:contact"]
create_options = ["new_individual"]
sets = { account = "@{customer.account}", reported_by = "@{customer.id}" }
fallback_fields = ["client_name", "client_phone"]

[[guided_creates.steps]]
name = "where"
kind = "place"
title = "Where is the work?"
object = "example.crm:site"
address_field = "address"
relationship = { object = "example.crm:site_contact", role_field = "roles", primary_field = "primary_contact" }
sets = { site = "@{where.id}" }
fallback_fields = ["address"]

[[guided_creates.steps]]
name = "work"
kind = "fields"
title = "What's needed?"
fields = ["name", "description"]

[[guided_creates.steps]]
name = "check"
kind = "review"
title = "Check and create"

[[guided_creates.create_options]]
name = "new_individual"
label = "New individual"

[[guided_creates.create_options.records]]
name = "household"
object = "example.crm:account"
values = { type = "consumer" }

[[guided_creates.create_options.records]]
name = "person"
object = "example.crm:contact"
fields = ["first_name", "last_name", "mobile"]
values = { account = "@{household.id}" }
"#;
        let manifest = |guided: &str| objects_manifest("example.work", &format!("{JOB}{guided}"));
        let parsed = manifest(GUIDED).expect("a valid guided create");
        let declared = &parsed.guided_creates[0];
        assert_eq!(declared.steps.len(), 4);
        assert_eq!(declared.steps[1].kind, crate::GuidedStepKind::Place);
        assert_eq!(declared.create_options[0].records.len(), 2);
        let stored = serde_json::to_value(&parsed).expect("json");
        assert_eq!(
            stored["guided_creates"][0]["steps"][0]["kind"],
            "pick_or_create"
        );
        let none = manifest("").expect("no guided creates");
        assert!(serde_json::to_value(&none)
            .expect("json")
            .get("guided_creates")
            .is_none());

        let refused = |guided: &str| match manifest(guided) {
            Err(ManifestError::InvalidGuidedCreate { reason, .. }) => reason,
            other => panic!("expected a guided create error, got {other:?}"),
        };
        let swap = |from: &str, to: &str| {
            assert!(GUIDED.contains(from), "{from}");
            GUIDED.replacen(from, to, 1)
        };
        // Names, labels and the object made.
        assert!(refused(&swap("name = \"new_job\"", "name = \"New job\"")).contains("name"));
        assert!(refused(&swap("label = \"New job\"", "label = \" \"")).contains("label"));
        assert!(refused(&swap(
            "object = \"job\"",
            "object = \"example.crm:account\""
        ))
        .contains("own objects"));
        assert!(
            refused(&swap("object = \"job\"", "object = \"ticket\"")).contains("does not declare")
        );
        assert!(refused(&swap("name = \"work\"", "name = \"customer\"")).contains("duplicate"));
        // Objects outside the plugin and its dependencies are refused.
        assert!(refused(&swap(
            "\"example.crm:contact\"]",
            "\"example.other:contact\"]"
        ))
        .contains("dependencies"));
        // Each kind takes only its own keys.
        assert!(refused(&swap(
            "fields = [\"name\", \"description\"]",
            "fields = [\"name\"]\nobjects = [\"job\"]"
        ))
        .contains("kind does not take"));
        assert!(
            refused(&swap("fields = [\"name\", \"description\"]", "fields = []"))
                .contains("1 to 12")
        );
        assert!(
            refused(&swap("\"name\", \"description\"]", "\"name\", \"due\"]"))
                .contains("does not declare")
        );
        assert!(
            refused(&swap("\"name\", \"description\"]", "\"name\", \"name\"]")).contains("twice")
        );
        assert!(refused(&swap("address_field = \"address\"\n", "")).contains("address field"));
        // The review is last.
        let early_review = GUIDED.replacen(
            "name = \"work\"\nkind = \"fields\"\ntitle = \"What's needed?\"\nfields = [\"name\", \"description\"]",
            "name = \"work\"\nkind = \"review\"\ntitle = \"What's needed?\"",
            1,
        );
        assert!(refused(&early_review).contains("last"));
        // Sets name lookup fields of the record being made, from this step
        // or an earlier one, written as references.
        assert!(refused(&swap(
            "site = \"@{where.id}\"",
            "description = \"@{where.id}\""
        ))
        .contains("lookup"));
        assert!(
            refused(&swap("site = \"@{where.id}\"", "site = \"@{work.id}\"")).contains("earlier")
        );
        // Sets come from steps that pick or make a record, never from a
        // fields or review step.
        let from_fields = GUIDED
            .replacen("sets = { site = \"@{where.id}\" }\n", "", 1)
            .replacen(
                "kind = \"review\"\ntitle = \"Check and create\"",
                "kind = \"pick_or_create\"\ntitle = \"Check and create\"\nobjects = [\"example.crm:site\"]\nsets = { site = \"@{work.id}\" }",
                1,
            );
        assert!(refused(&from_fields).contains("picks or makes"));
        // A reference to a field of the plugin's own object must name one it
        // declares; a dependency's fields are checked when it is enabled.
        let own_customer = swap(
            "objects = [\"example.crm:account\", \"example.crm:contact\"]",
            "objects = [\"job\"]",
        );
        manifest(&own_customer).expect("job declares account");
        assert!(refused(&own_customer.replacen(
            "account = \"@{customer.account}\"",
            "account = \"@{customer.nonexistent}\"",
            1
        ))
        .contains("does not declare"));
        manifest(&swap(
            "account = \"@{customer.account}\"",
            "account = \"@{customer.unknown_here}\"",
        ))
        .expect("a dependency's field is checked when the plugin is enabled");
        assert!(
            refused(&swap("site = \"@{where.id}\"", "site = \"@where.id\"")).contains("written")
        );
        assert!(
            refused(&swap("site = \"@{where.id}\"", "account = \"@{where.id}\""))
                .contains("same field")
        );
        assert!(refused(&swap(
            "fallback_fields = [\"address\"]",
            "fallback_fields = [\"postcode\"]"
        ))
        .contains("does not declare"));
        // Create options are declared, offered once, and refer back only.
        assert!(refused(&swap(
            "create_options = [\"new_individual\"]",
            "create_options = [\"new_business\"]"
        ))
        .contains("does not declare"));
        assert!(
            refused(&swap("create_options = [\"new_individual\"]\n", ""))
                .contains("offered by a step")
        );
        assert!(refused(&swap(
            "account = \"@{household.id}\"",
            "account = \"@{person.id}\""
        ))
        .contains("earlier in the option"));
        assert!(refused(&swap(
            "values = { type = \"consumer\" }",
            &format!("values = {{ type = \"{}\" }}", "c".repeat(256))
        ))
        .contains("255"));
        // Limits: steps and records.
        let many_steps: String = (0..8)
            .map(|index| {
                format!(
                    "\n[[guided_creates.steps]]\nname = \"more_{index}\"\nkind = \"fields\"\ntitle = \"More\"\nfields = [\"description\"]\n"
                )
            })
            .collect();
        let crowded = GUIDED.replacen(
            "\n[[guided_creates.steps]]\nname = \"check\"",
            &format!("{many_steps}\n[[guided_creates.steps]]\nname = \"check\""),
            1,
        );
        assert!(refused(&crowded).contains("1 to 8 steps"));
        let big_option: String = (0..4)
            .map(|index| {
                format!(
                    "\n[[guided_creates.create_options.records]]\nname = \"extra_{index}\"\nobject = \"example.crm:note\"\n"
                )
            })
            .collect();
        assert!(refused(&format!("{GUIDED}{big_option}")).contains("1 to 4 records"));
        let heavy_steps: String = (0..2)
            .map(|index| {
                format!(
                    "\n[[guided_creates.steps]]\nname = \"extra_{index}\"\nkind = \"pick_or_create\"\ntitle = \"Extra\"\nobjects = [\"example.crm:note\"]\ncreate_options = [\"notes_{index}\"]\n"
                )
            })
            .collect();
        let heavy_options: String = (0..2)
            .map(|index| {
                let records: String = (0..4)
                    .map(|record| {
                        format!(
                            "\n[[guided_creates.create_options.records]]\nname = \"note_{record}\"\nobject = \"example.crm:note\"\n"
                        )
                    })
                    .collect();
                format!(
                    "\n[[guided_creates.create_options]]\nname = \"notes_{index}\"\nlabel = \"Notes\"\n{records}"
                )
            })
            .collect();
        let heavy = format!(
            "{}{heavy_options}",
            GUIDED.replacen(
                "\n[[guided_creates.steps]]\nname = \"check\"",
                &format!("{heavy_steps}\n[[guided_creates.steps]]\nname = \"check\""),
                1,
            )
        );
        assert!(refused(&heavy).contains("at most 10 records"));
        // Unknown keys and kinds are refused when the manifest is read.
        assert!(matches!(
            manifest(&swap("kind = \"fields\"", "kind = \"script\"")),
            Err(ManifestError::Parse(_))
        ));
        assert!(matches!(
            manifest(&swap(
                "title = \"What's needed?\"",
                "title = \"What's needed?\"\nrun = \"x\""
            )),
            Err(ManifestError::Parse(_))
        ));
    }

    #[test]
    fn dashboard_cards_are_validated_when_the_manifest_is_read() {
        const WORK: &str = r#"
[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open", default = true }]

[[objects.fields]]
name = "due"
label = "Due"
field_type = "date"
indexed = true

[[reports]]
name = "open_tasks"
label = "Open tasks"
query = "SELECT COUNT() tasks FROM example.work:task"
chart = "metric"
value_column = "tasks"
"#;
        const CARDS: &str = r#"
[[dashboard_cards]]
name = "my_tasks"
label = "My tasks"
description = "Open tasks you own"
presentation = "list"
query = "SELECT name, example.work:status, example.work:due FROM example.work:task WHERE owner = $me AND example.work:status = 'open' ORDER BY example.work:due"
fields = ["example.work:due", "example.work:status"]
target = { object = "task", view = "calendar" }

[[dashboard_cards]]
name = "next_task"
label = "Next task"
presentation = "next"
query = "SELECT name, owner FROM example.work:task WHERE owner = $me ORDER BY example.work:due LIMIT 1"
fields = ["owner"]

[[dashboard_cards]]
name = "open_count"
label = "Open"
presentation = "count"
query = "select count() open FROM example.work:task WHERE example.work:status = 'open'"

[[dashboard_cards]]
name = "open_report"
label = "Open tasks"
presentation = "report"
report = "open_tasks"
target = { report = "open_tasks" }

[[dashboard_cards]]
name = "accounts"
label = "Accounts"
presentation = "count"
query = "SELECT COUNT() FROM example.crm:account"
"#;
        let manifest = |cards: &str, app_cards: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    "{TASK}{WORK}\n[dependencies.\"example.crm\"]\nversion = \">=0.1.0\"\n{cards}\n[[apps]]\nname = \"work\"\nlabel = \"Work\"\nicon = \"tasks\"\nitems = [{{ object = \"task\" }}]\ncards = [{app_cards}]\n"
                ),
            )
        };
        let valid_cards = "\"next_task\", \"my_tasks\", \"example.crm:pipeline\"";
        let parsed = manifest(CARDS, valid_cards).expect("valid cards");
        assert_eq!(parsed.dashboard_cards.len(), 5);
        assert_eq!(
            parsed.dashboard_cards[0].presentation,
            crate::CardPresentation::List
        );
        assert_eq!(parsed.apps[0].cards.len(), 3);
        let refused = |cards: &str| match manifest(cards, "") {
            Err(ManifestError::InvalidDashboardCard { reason, .. }) => reason,
            other => panic!("expected a card error, got {other:?}"),
        };
        let swap = |from: &str, to: &str| {
            assert!(CARDS.contains(from), "{from}");
            CARDS.replacen(from, to, 1)
        };
        assert!(refused(&swap("\"my_tasks\"", "\"My tasks\"")).contains("name"));
        assert!(refused(&swap("\"open_count\"", "\"my_tasks\"")).contains("duplicate"));
        assert!(refused(&swap("label = \"Open\"", "label = \"\"")).contains("label"));
        let long = format!("description = \"{}\"", "d".repeat(201));
        assert!(
            refused(&swap("description = \"Open tasks you own\"", &long)).contains("description")
        );
        // Unknown keys and presentations are refused.
        assert!(manifest(
            &swap("presentation = \"next\"", "presentation = \"map\""),
            ""
        )
        .is_err());
        assert!(manifest(&format!("{CARDS}colour = \"red\"\n"), "").is_err());
        // The query: present, shaped for the presentation, over own or
        // dependency objects.
        assert!(refused(&swap(
            "query = \"select count() open FROM example.work:task WHERE example.work:status = 'open'\"\n",
            ""
        ))
        .contains("has a query"));
        assert!(refused(&swap(
            "FROM example.work:task WHERE owner = $me ORDER",
            "FROM example.work:project WHERE owner = $me ORDER"
        ))
        .contains("does not declare"));
        assert!(
            refused(&swap("example.crm:account", "example.other:account")).contains("dependency")
        );
        assert!(refused(&swap("select count() open", "select name")).contains("COUNT()"));
        assert!(refused(&swap(
            "WHERE example.work:status = 'open'\"",
            "GROUP BY example.work:status\""
        ))
        .contains("COUNT()"));
        assert!(refused(&swap("SELECT name, owner", "SELECT COUNT()")).contains("aggregates"));
        assert!(refused(&swap(
            "query = \"SELECT name, owner",
            "query = \"name, owner"
        ))
        .contains("SELECT"));
        // Fields: selected as written, the object's own, at most three.
        assert!(
            refused(&swap("fields = [\"owner\"]", "fields = [\"created_at\"]")).contains("selects")
        );
        assert!(refused(&swap(
            "fields = [\"example.work:due\", \"example.work:status\"]",
            "fields = [\"example.work:due\", \"example.work:due\"]"
        ))
        .contains("duplicate"));
        assert!(refused(
            &swap(
                "SELECT name, example.work:status, example.work:due",
                "SELECT name, example.work:status, example.work:due, example.work:missing"
            )
            .replace(
                "fields = [\"example.work:due\"",
                "fields = [\"example.work:missing\""
            )
        )
        .contains("declares"));
        assert!(refused(&swap(
            "fields = [\"example.work:due\", \"example.work:status\"]",
            "fields = [\"example.work:due\", \"example.work:status\", \"name\", \"owner\"]"
        ))
        .contains("at most 3"));
        // Report cards name one of the plugin's reports, and nothing else.
        assert!(refused(&swap(
            "report = \"open_tasks\"\ntarget",
            "report = \"closed\"\ntarget"
        ))
        .contains("reports"));
        assert!(refused(&swap(
            "presentation = \"report\"",
            "presentation = \"report\"\nquery = \"SELECT COUNT() FROM example.work:task\""
        ))
        .contains("no query"));
        assert!(refused(&swap(
            "presentation = \"count\"\nquery = \"SELECT COUNT() FROM example.crm",
            "presentation = \"count\"\nreport = \"open_tasks\"\nquery = \"SELECT COUNT() FROM example.crm"
        ))
        .contains("only a report card"));
        // Targets name what app items may.
        assert!(refused(&swap(
            "target = { report = \"open_tasks\" }",
            "target = { object = \"task\", report = \"open_tasks\" }"
        ))
        .contains("exactly one"));
        assert!(refused(&swap(
            "target = { report = \"open_tasks\" }",
            "target = { object = \"project\" }"
        ))
        .contains("target"));
        // At most twelve.
        let many = (0..13)
            .map(|index| format!("[[dashboard_cards]]\nname = \"c{index}\"\nlabel = \"C\"\npresentation = \"count\"\nquery = \"SELECT COUNT() FROM example.work:task\"\n"))
            .collect::<String>();
        assert!(refused(&many).contains("at most 12"));

        // An app's cards: own or a dependency's, no duplicates, at most 8.
        let app_refused = |app_cards: &str| match manifest(CARDS, app_cards) {
            Err(ManifestError::InvalidApp { reason, .. }) => reason,
            other => panic!("expected an app error, got {other:?}"),
        };
        assert!(app_refused("\"missing\"").contains("does not declare"));
        assert!(app_refused("\"example.other:card\"").contains("dependencies"));
        assert!(app_refused("\"next_task\", \"example.work:next_task\"").contains("duplicate"));
        assert!(app_refused("\"Next\"").contains("valid name"));
        let nine = vec!["\"example.crm:a\""; 1]
            .into_iter()
            .chain((0..8).map(|_| "\"x\""))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(app_refused(&nine).contains("at most 8"));
        // Left out of the stored manifest when there are none.
        let none = objects_manifest("example.work", TASK).expect("no cards");
        assert!(serde_json::to_value(&none)
            .expect("json")
            .get("dashboard_cards")
            .is_none());
    }

    #[test]
    fn count_card_comparisons_are_validated_when_the_manifest_is_read() {
        const CARDS: &str = r#"
[[dashboard_cards]]
name = "done_today"
label = "Done today"
presentation = "count"
query = "SELECT COUNT() done FROM example.work:task WHERE owner = $me AND updated_at = TODAY"
compare = { query = "SELECT COUNT() done FROM example.work:task WHERE owner = $me AND updated_at = YESTERDAY", label = "yesterday" }

[[dashboard_cards]]
name = "mine"
label = "Mine"
presentation = "list"
query = "SELECT name FROM example.work:task WHERE owner = $me"
"#;
        let manifest = |cards: &str| objects_manifest("example.work", &format!("{TASK}{cards}"));
        let parsed = manifest(CARDS).expect("a valid comparison");
        let compare = parsed.dashboard_cards[0]
            .compare
            .as_ref()
            .expect("the comparison");
        assert_eq!(compare.label, "yesterday");
        assert!(compare.query.ends_with("YESTERDAY"));
        // Stored as declared, and left out when a card has none.
        let json = serde_json::to_value(&parsed).expect("json");
        assert_eq!(json["dashboard_cards"][0]["compare"]["label"], "yesterday");
        assert!(json["dashboard_cards"][1].get("compare").is_none());

        let refused = |cards: &str| match manifest(cards) {
            Err(ManifestError::InvalidDashboardCard { card, reason }) => {
                assert!(!card.is_empty());
                reason
            }
            other => panic!("expected a card error, got {other:?}"),
        };
        let swap = |from: &str, to: &str| {
            assert!(CARDS.contains(from), "{from}");
            CARDS.replacen(from, to, 1)
        };
        // Only a count card compares.
        let on_list = swap(
            "WHERE owner = $me\"\n",
            "WHERE owner = $me\"\ncompare = { query = \"SELECT COUNT() FROM example.work:task\", label = \"before\" }\n",
        );
        assert!(refused(&on_list).contains("only a count card"));
        // The label: short, declared text.
        assert!(refused(&swap("label = \"yesterday\"", "label = \" \"")).contains("label"));
        let long = format!("label = \"{}\"", "y".repeat(41));
        assert!(refused(&swap("label = \"yesterday\"", &long)).contains("1 to 40"));
        assert!(manifest(&swap("label = \"yesterday\"", "label = \"y\\u0007\"")).is_err());
        // The query: a count over the card's own object, without GROUP BY.
        assert!(refused(&swap(
            "compare = { query = \"SELECT COUNT() done FROM",
            "compare = { query = \"SELECT name FROM"
        ))
        .contains("COUNT()"));
        assert!(refused(&swap(
            "updated_at = YESTERDAY\"",
            "updated_at = YESTERDAY GROUP BY owner\""
        ))
        .contains("GROUP BY"));
        assert!(refused(&swap(
            "compare = { query = \"SELECT COUNT() done FROM example.work:task",
            "compare = { query = \"SELECT COUNT() done FROM example.work:project"
        ))
        .contains("own object"));
        assert!(refused(&swap(
            "compare = { query = \"SELECT COUNT() done FROM",
            "compare = { query = \"COUNT() done FROM"
        ))
        .contains("SELECT"));
        assert!(refused(&swap(
            "compare = { query = \"SELECT COUNT() done FROM example.work:task WHERE owner = $me AND updated_at = YESTERDAY\"",
            "compare = { query = \" \""
        ))
        .contains("1 to 10000"));
        // Both keys are required, and no other key is allowed.
        assert!(manifest(&swap(", label = \"yesterday\"", "")).is_err());
        assert!(manifest(&swap(
            "label = \"yesterday\"",
            "label = \"yesterday\", colour = \"red\""
        ))
        .is_err());
    }

    #[test]
    fn starting_automations_are_validated_when_the_manifest_is_read() {
        let manifest = |automation: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    r#"{TASK}
[[objects.fields]]
name = "hours"
label = "Hours"
field_type = "number"

[[objects.fields]]
name = "note"
label = "Note"
field_type = "text"
max_length = 10

[[objects.automations]]
{automation}
"#
                ),
            )
        };
        let valid = r#"name = "estimate"
trigger = "create"
condition = "ISBLANK(example.work:hours)"
set = [{ field = "hours", formula = "1" }, { field = "note", formula = "'estimated'" }]"#;
        let parsed = manifest(valid).expect("a valid automation");
        let automation = &parsed.objects[0].automations[0];
        assert_eq!(
            automation.trigger,
            crate::objects::ObjectAutomationTrigger::Create
        );
        assert_eq!(automation.set.len(), 2);
        let refused = |change: &str| object_reason(manifest(change));
        assert!(refused(&valid.replace("\"estimate\"", "\"Estimate\"")).contains("name"));
        assert!(refused(&valid.replace("field = \"note\"", "field = \"nope\"")).contains("own"));
        assert!(refused(&valid.replace("field = \"note\"", "field = \"hours\"")).contains("once"));
        assert!(refused(&valid.replace("formula = \"1\"", "formula = \" \"")).contains("formula"));
        assert!(refused(&valid.replace(
            "condition = \"ISBLANK(example.work:hours)\"",
            "condition = \"\""
        ))
        .contains("condition"));
        let set_line = valid.lines().last().expect("set line");
        assert!(refused(&valid.replace(set_line, "set = []")).contains("between"));
        assert!(manifest(&valid.replace("trigger = \"create\"", "trigger = \"delete\"")).is_err());
        assert!(manifest(&format!("{valid}\nfoo = 1")).is_err());
        // Names are unique per object.
        let twice = objects_manifest(
            "example.work",
            &format!(
                r#"{TASK}
[[objects.fields]]
name = "hours"
label = "Hours"
field_type = "number"

[[objects.automations]]
name = "estimate"
trigger = "create"
set = [{{ field = "hours", formula = "1" }}]

[[objects.automations]]
name = "estimate"
trigger = "update"
set = [{{ field = "hours", formula = "2" }}]
"#
            ),
        );
        assert!(object_reason(twice).contains("duplicate"));
    }

    const VISIT_WORK: &str = r#"
[[objects]]
name = "visit"
label = "Visit"
plural_label = "Visits"
key_prefix = "vis"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [
  { value = "planned", label = "Planned", default = true },
  { value = "going", label = "Going" },
  { value = "done", label = "Done" },
]

[[objects.fields]]
name = "tags"
label = "Tags"
field_type = "multi_picklist"
options = [{ value = "a", label = "A" }]

[[objects.fields]]
name = "notes"
label = "Notes"
field_type = "long_text"
"#;

    #[test]
    fn quick_actions_and_rules_are_validated_when_the_manifest_is_read() {
        let manifest =
            |extra: &str| objects_manifest("example.work", &format!("{VISIT_WORK}{extra}"));
        let valid = r#"
[[objects.quick_actions]]
name = "finish"
label = "Finish"
fields = ["notes"]
presets = { status = "done" }
offered_when = { field = "status", values = ["planned", "going"] }

[[objects.validation_rules]]
name = "notes_when_done"
description = "Done visits say what was done"
condition = "ISPICKVAL(example.work:status, 'done') && ISBLANK(example.work:notes)"
message = "Say what was done."
error_field = "notes"
"#;
        let parsed = manifest(valid).expect("valid actions and rules");
        let action = &parsed.objects[0].quick_actions[0];
        assert_eq!(action.fields, ["notes"]);
        assert_eq!(
            action.offered_when.as_ref().map(|when| when.values.len()),
            Some(2)
        );
        assert_eq!(
            parsed.objects[0].validation_rules[0].name,
            "notes_when_done"
        );
        // Stored as declared, and left out when an object has none.
        let json = serde_json::to_value(&parsed).expect("json");
        assert_eq!(json["objects"][0]["quick_actions"][0]["name"], "finish");
        let bare = manifest("").expect("no actions");
        let json = serde_json::to_value(&bare).expect("json");
        assert!(json["objects"][0].get("quick_actions").is_none());
        assert!(json["objects"][0].get("validation_rules").is_none());

        let refused = |from: &str, to: &str| {
            assert!(valid.contains(from), "{from}");
            object_reason(manifest(&valid.replacen(from, to, 1)))
        };
        assert!(refused("name = \"finish\"", "name = \"Finish\"").contains("name"));
        assert!(refused("label = \"Finish\"", "label = \" \"").contains("label"));
        assert!(refused("fields = [\"notes\"]", "fields = [\"nope\"]").contains("own fields"));
        assert!(
            refused("fields = [\"notes\"]", "fields = [\"notes\", \"notes\"]").contains("once")
        );
        assert!(
            refused("presets = { status = \"done\" }", "presets = { nope = 1 }")
                .contains("presets only")
        );
        assert!(refused(
            "fields = [\"notes\"]\npresets = { status = \"done\" }",
            "fields = []\npresets = {}"
        )
        .contains("asks for a field or sets a preset"));
        // Offered by one of the object's single-value picklists and its values.
        assert!(refused("field = \"status\"", "field = \"tags\"").contains("single-value"));
        assert!(refused("field = \"status\"", "field = \"notes\"").contains("single-value"));
        assert!(refused("\"planned\", \"going\"", "\"planned\", \"gone\"")
            .contains("picklist's values"));
        assert!(refused("\"planned\", \"going\"", "\"planned\", \"planned\"").contains("once"));
        assert!(refused("values = [\"planned\", \"going\"]", "values = []").contains("1 to 50"));
        // Rules: a name, a condition, a one-line message and the object's field.
        assert!(refused("name = \"notes_when_done\"", "name = \"Notes\"").contains("name"));
        assert!(refused(
            "condition = \"ISPICKVAL(example.work:status, 'done') && ISBLANK(example.work:notes)\"",
            "condition = \" \""
        )
        .contains("condition"));
        assert!(refused("message = \"Say what was done.\"", "message = \"\"").contains("message"));
        assert!(
            refused("error_field = \"notes\"", "error_field = \"nope\"").contains("error field")
        );
        assert!(manifest(&format!("{valid}colour = \"red\"\n")).is_err());
        // Names are unique per object.
        let twice = format!(
            "{valid}\n[[objects.quick_actions]]\nname = \"finish\"\nlabel = \"Again\"\npresets = {{ status = \"going\" }}\n"
        );
        assert!(object_reason(manifest(&twice)).contains("duplicate"));
        let twice = format!(
            "{valid}\n[[objects.validation_rules]]\nname = \"notes_when_done\"\ncondition = \"true\"\nmessage = \"No\"\n"
        );
        assert!(object_reason(manifest(&twice)).contains("duplicate"));
    }

    #[test]
    fn next_card_checklists_are_validated_when_the_manifest_is_read() {
        const ITEMS: &str = r#"
[[objects]]
name = "item"
label = "Item"
plural_label = "Items"
key_prefix = "itm"

[[objects.fields]]
name = "visit"
label = "Visit"
field_type = "lookup"
reference_object = "example.work:visit"

[[objects.fields]]
name = "done"
label = "Done"
field_type = "boolean"

[[objects.fields]]
name = "required"
label = "Required"
field_type = "boolean"

[[objects.fields]]
name = "position"
label = "Position"
field_type = "number"
scale = 0

[[dashboard_cards]]
name = "next_visit"
label = "Next visit"
presentation = "next"
query = "SELECT name, example.work:status FROM example.work:visit WHERE owner = $me"
fields = ["example.work:status"]
checklist = { object = "item", field = "visit", done = "done", required = "required", order = "position", shown_when = { field = "status", values = ["going"] } }
"#;
        let manifest =
            |cards: &str| objects_manifest("example.work", &format!("{VISIT_WORK}{cards}"));
        let parsed = manifest(ITEMS).expect("a valid checklist");
        let checklist = parsed.dashboard_cards[0]
            .checklist
            .as_ref()
            .expect("the checklist");
        assert_eq!(checklist.object, "item");
        assert_eq!(checklist.required.as_deref(), Some("required"));
        let refused = |from: &str, to: &str| {
            assert!(ITEMS.contains(from), "{from}");
            match manifest(&ITEMS.replacen(from, to, 1)) {
                Err(ManifestError::InvalidDashboardCard { reason, .. }) => reason,
                other => panic!("expected a card error, got {other:?}"),
            }
        };
        assert!(
            refused("presentation = \"next\"", "presentation = \"list\"")
                .contains("only a next card")
        );
        assert!(refused("object = \"item\"", "object = \"nope\"").contains("own objects"));
        assert!(refused("field = \"visit\", done", "field = \"done\", done").contains("lookup"));
        assert!(refused("done = \"done\"", "done = \"position\"").contains("done field"));
        assert!(
            refused("required = \"required\"", "required = \"visit\"").contains("required field")
        );
        assert!(refused("order = \"position\"", "order = \"done\"").contains("order field"));
        assert!(refused("values = [\"going\"]", "values = [\"gone\"]").contains("shown_when"));
        assert!(
            refused("field = \"status\", values", "field = \"tags\", values")
                .contains("shown_when")
        );
    }

    #[test]
    fn a_list_cards_map_is_validated_when_the_manifest_is_read() {
        const CARD: &str = r#"
[[objects.fields]]
name = "begins"
label = "Begins"
field_type = "date_time"

[[objects.fields]]
name = "over"
label = "Over"
field_type = "date_time"

[[objects.fields]]
name = "place"
label = "Place"
field_type = "address"

[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "example.work:site"

[[objects]]
name = "site"
label = "Site"
plural_label = "Sites"
key_prefix = "sit"

[[objects.fields]]
name = "access"
label = "Access"
field_type = "long_text"

[[dashboard_cards]]
name = "todays"
label = "Today"
presentation = "list"
query = "SELECT name FROM example.work:visit WHERE owner = $me"
map = { address = "place", starts = "begins", ends = "over", status = "status" }
through = { lookup = "site", fields = ["access"] }
"#;
        let manifest =
            |cards: &str| objects_manifest("example.work", &format!("{VISIT_WORK}{cards}"));
        let parsed = manifest(CARD).expect("a valid map");
        let map = parsed.dashboard_cards[0].map.as_ref().expect("the map");
        assert_eq!(map.address, "place");
        assert_eq!(map.ends.as_deref(), Some("over"));
        manifest(&CARD.replacen("ends = \"over\", ", "", 1)).expect("an end is optional");
        let refused = |from: &str, to: &str| {
            assert!(CARD.contains(from), "{from}");
            match manifest(&CARD.replacen(from, to, 1)) {
                Err(ManifestError::InvalidDashboardCard { reason, .. }) => reason,
                other => panic!("expected a card error, got {other:?}"),
            }
        };
        assert!(
            refused("presentation = \"list\"", "presentation = \"next\"")
                .contains("only a list card has a map")
        );
        assert!(refused("address = \"place\"", "address = \"begins\"").contains("address"));
        assert!(refused("starts = \"begins\"", "starts = \"place\"").contains("date and time"));
        assert!(refused("ends = \"over\"", "ends = \"nope\"").contains("date and time"));
        assert!(refused("status = \"status\"", "status = \"site\"").contains("picklist"));
        // Without a map a list has nowhere to show another record's fields.
        assert!(refused(
            "map = { address = \"place\", starts = \"begins\", ends = \"over\", status = \"status\" }\n",
            ""
        )
        .contains("through fields"));
        assert!(refused("fields = [\"access\"]", "fields = []").contains("1 to 3"));
        // Nor has a count or a report card a map.
        assert!(refused(
            "presentation = \"list\"\nquery = \"SELECT name FROM",
            "presentation = \"count\"\nquery = \"SELECT COUNT() FROM"
        )
        .contains("only a list card has a map"));
    }

    #[test]
    fn next_card_actions_and_through_fields_are_validated_when_the_manifest_is_read() {
        const CARD: &str = r#"
[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "example.work:site"

[[objects.quick_actions]]
name = "go"
label = "Go"
presets = { status = "going" }

[[objects.quick_actions]]
name = "finish"
label = "Finish"
fields = ["notes"]
presets = { status = "done" }

[[objects]]
name = "site"
label = "Site"
plural_label = "Sites"
key_prefix = "sit"

[[objects.fields]]
name = "address"
label = "Address"
field_type = "text"

[[objects.fields]]
name = "access"
label = "Access"
field_type = "long_text"

[[objects.fields]]
name = "manager"
label = "Manager"
field_type = "lookup"
reference_object = "example.work:site"

[[objects.fields]]
name = "kind"
label = "Kind"
field_type = "picklist"
options = [{ value = "home", label = "Home" }]

[[dashboard_cards]]
name = "next_visit"
label = "Next visit"
presentation = "next"
query = "SELECT name, example.work:status FROM example.work:visit WHERE owner = $me"
actions = ["go", "finish"]
through = { lookup = "site", fields = ["address", "access"] }
"#;
        let manifest =
            |cards: &str| objects_manifest("example.work", &format!("{VISIT_WORK}{cards}"));
        let parsed = manifest(CARD).expect("valid actions and through fields");
        let card = &parsed.dashboard_cards[0];
        assert_eq!(card.actions, ["go", "finish"]);
        assert_eq!(
            card.through.as_ref().map(|through| through.fields.len()),
            Some(2)
        );
        // An update action that asks for nothing is declared with presets.
        assert!(parsed.objects[0].quick_actions[0].fields.is_empty());
        let refused = |from: &str, to: &str| {
            assert!(CARD.contains(from), "{from}");
            match manifest(&CARD.replacen(from, to, 1)) {
                Err(ManifestError::InvalidDashboardCard { reason, .. }) => reason,
                other => panic!("expected a card error, got {other:?}"),
            }
        };
        assert!(
            refused("presentation = \"next\"", "presentation = \"list\"")
                .contains("only a next card")
        );
        assert!(refused("[\"go\", \"finish\"]", "[\"go\", \"fly\"]")
            .contains("quick actions its object declares"));
        assert!(refused("[\"go\", \"finish\"]", "[\"go\", \"go\"]").contains("once"));
        assert!(refused(
            "[\"go\", \"finish\"]",
            "[\"go\", \"finish\", \"go\", \"finish\"]"
        )
        .contains("at most 3"));
        assert!(refused("lookup = \"site\"", "lookup = \"status\"").contains("lookup"));
        assert!(
            refused("[\"address\", \"access\"]", "[\"address\", \"postcode\"]")
                .contains("looked-up object")
        );
        assert!(refused("[\"address\", \"access\"]", "[]").contains("1 to 3"));
        // Only fields a card shows as plain text, without their definition:
        // a lookup's id or a picklist's stored value would read wrong.
        for typed in ["manager", "kind"] {
            assert!(
                refused(
                    "[\"address\", \"access\"]",
                    &format!("[\"address\", \"{typed}\"]")
                )
                .contains("text"),
                "{typed}"
            );
        }
        // An action declares that it always asks for a second press.
        assert!(!parsed.objects[0].quick_actions[1].confirm);
        let confirming = manifest(&CARD.replacen(
            "fields = [\"notes\"]",
            "fields = [\"notes\"]\nconfirm = true",
            1,
        ))
        .expect("an action that confirms");
        assert!(confirming.objects[0].quick_actions[1].confirm);
    }

    /// A quick action may say that the member travels to the record's
    /// address once it has run (ADR 0041 §10, "On the way").
    #[test]
    fn a_quick_actions_journey_is_validated_when_the_manifest_is_read() {
        const GOING: &str = r#"
[[objects.fields]]
name = "place"
label = "Place"
field_type = "address"

[[objects.quick_actions]]
name = "go"
label = "Go"
presets = { status = "going" }
offered_when = { field = "status", values = ["planned"] }
journey = { address = "place", undo = "stay" }

[[objects.quick_actions]]
name = "stay"
label = "Stay"
presets = { status = "planned" }
offered_when = { field = "status", values = ["going"] }
confirm = true
"#;
        let manifest =
            |extra: &str| objects_manifest("example.work", &format!("{VISIT_WORK}{extra}"));
        let parsed = manifest(GOING).expect("a journey");
        let actions = &parsed.objects[0].quick_actions;
        let journey = actions[0].journey.as_ref().expect("declared");
        assert_eq!(journey.address, "place");
        assert_eq!(journey.undo.as_deref(), Some("stay"));
        assert!(actions[1].journey.is_none());
        // An action without one is stored as it always was.
        let json = serde_json::to_value(&parsed).expect("json");
        assert!(json["objects"][0]["quick_actions"][1]
            .get("journey")
            .is_none());
        // Taking it back is optional.
        assert!(manifest(&GOING.replacen(", undo = \"stay\"", "", 1)).is_ok());

        let refused = |from: &str, to: &str| {
            assert!(GOING.contains(from), "{from}");
            object_reason(manifest(&GOING.replacen(from, to, 1)))
        };
        for other in ["notes", "nowhere"] {
            assert!(
                refused("address = \"place\"", &format!("address = \"{other}\""))
                    .contains("address fields"),
                "{other}"
            );
        }
        // Another of the object's actions, and never the action itself.
        for other in ["fly", "go"] {
            assert!(
                refused("undo = \"stay\"", &format!("undo = \"{other}\""))
                    .contains("another of the object's quick actions"),
                "{other}"
            );
        }
        // It is one tap: it asks for nothing and sends nobody a text.
        for more in [
            "fields = [\"notes\"]",
            "message = { to = [\"phone\"], template = { en = \"No.\" } }",
        ] {
            let with_more = format!("{GOING}{more}\n");
            assert!(
                object_reason(manifest(&with_more))
                    .contains("neither asks for fields nor prepares a message"),
                "{more}"
            );
        }
        // What the action set is what says that the member is on the way.
        assert!(
            refused("presets = { status = \"going\" }", "fields = [\"notes\"]")
                .contains("sets a value")
        );
    }

    #[test]
    fn a_cards_field_paths_are_validated_when_the_manifest_is_read() {
        const CARDS: &str = r#"
[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "example.work:site"

[[objects]]
name = "site"
label = "Site"
plural_label = "Sites"
key_prefix = "sit"

[[objects.fields]]
name = "client"
label = "Client"
field_type = "text"
max_length = 255

[[objects.fields]]
name = "phone"
label = "Phone"
field_type = "phone"

[[objects.fields]]
name = "place"
label = "Place"
field_type = "address"

[[objects.fields]]
name = "parent"
label = "Parent"
field_type = "lookup"
reference_object = "example.work:site"

[[objects.fields]]
name = "customer"
label = "Customer"
field_type = "related_to"

[[dashboard_cards]]
name = "next_visit"
label = "Next visit"
presentation = "next"
query = "SELECT name FROM example.work:visit WHERE owner = $me"
through = { lookup = "site", fields = ["client"], prefer = { client = ["customer.name", "parent.client"] } }
address_fallback = "site.place"

[[dashboard_cards]]
name = "sites"
label = "Sites"
presentation = "list"
query = "SELECT name, example.work:client, example.work:parent FROM example.work:site"
fields = ["example.work:client", "example.work:parent"]
prefer = { "example.work:client" = ["customer.name"] }

[[record_calls]]
object = "visit"
numbers = [
  { phone = "site.customer.telephone", name = "site.customer.name" },
  { phone = "site.phone", name = "site.client" },
]
"#;
        let manifest =
            |cards: &str| objects_manifest("example.work", &format!("{VISIT_WORK}{cards}"));
        let parsed = manifest(CARDS).expect("valid paths");
        let next = &parsed.dashboard_cards[0];
        let numbers = &parsed.record_calls[0].numbers;
        assert_eq!(numbers[0].phone, "site.customer.telephone");
        assert_eq!(numbers[1].name.as_deref(), Some("site.client"));
        assert_eq!(next.address_fallback.as_deref(), Some("site.place"));
        assert_eq!(
            parsed.dashboard_cards[1].prefer["example.work:client"],
            ["customer.name"]
        );
        let refused = |from: &str, to: &str| {
            assert!(CARDS.contains(from), "{from}");
            match manifest(&CARDS.replacen(from, to, 1)) {
                Err(ManifestError::InvalidDashboardCard { reason, .. }) => reason,
                other => panic!("expected a card error, got {other:?}"),
            }
        };
        // Whom a record's Call dials: phone fields, with a text for a name.
        let calls = |from: &str, to: &str| {
            assert!(CARDS.contains(from), "{from}");
            match manifest(&CARDS.replacen(from, to, 1)) {
                Err(ManifestError::InvalidRecordCall { reason, .. }) => reason,
                other => panic!("expected a call error, got {other:?}"),
            }
        };
        for path in [
            "site.client",
            "site.nope",
            "site",
            "nope.phone",
            "site.client.phone",
            "site.parent.parent.phone",
            "site.Customer.telephone",
        ] {
            let reason = calls("\"site.phone\"", &format!("\"{path}\""));
            assert!(reason.contains("phone field"), "{path}: {reason}");
        }
        for path in ["site.place", "site.parent", "nope", "a.b.c.name"] {
            let reason = calls("name = \"site.client\"", &format!("name = \"{path}\""));
            assert!(reason.contains("text field"), "{path}: {reason}");
        }
        let one = "{ phone = \"site.phone\", name = \"site.client\" },";
        assert!(calls(one, &one.repeat(4)).contains("1 to 4"));
        assert!(
            calls("object = \"visit\"\nnumbers", "object = \"nope\"\nnumbers")
                .contains("own objects")
        );
        let again =
            "[[record_calls]]\nobject = \"visit\"\nnumbers = [{ phone = \"site.phone\" }]\n";
        assert!(calls("[[record_calls]]", &format!("{again}[[record_calls]]")).contains("once"));
        // The address: one of a looked-up record's address fields, on a
        // card that shows one.
        for path in ["place", "site.client", "site.parent.place", "nope.place"] {
            let reason = refused("\"site.place\"", &format!("\"{path}\""));
            assert!(reason.contains("falls back"), "{path}: {reason}");
        }
        assert!(refused(
            "prefer = { \"example.work:client\" = [\"customer.name\"] }",
            "address_fallback = \"parent.place\""
        )
        .contains("with a map"));
        // What is preferred: text, to a text field the card shows.
        for paths in [
            "[]",
            "[\"phone.x\"]",
            "[\"parent\"]",
            "[\"place\"]",
            // With the card's lookup, three references.
            "[\"parent.parent.client\"]",
        ] {
            let reason = refused("[\"customer.name\", \"parent.client\"]", paths);
            assert!(reason.contains("prefers"), "{paths}: {reason}");
        }
        assert!(refused("prefer = { client =", "prefer = { phone =").contains("through fields"));
        assert!(refused(
            "prefer = { \"example.work:client\"",
            "prefer = { \"example.work:parent\""
        )
        .contains("a text field it shows"));
    }

    #[test]
    fn related_actions_are_validated_when_the_manifest_is_read() {
        let manifest = |action: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    r#"{TASK}
[[objects.fields]]
name = "about"
label = "About"
field_type = "related_to"

[[objects.fields]]
name = "note"
label = "Note"
field_type = "text"
max_length = 10

[[objects.fields]]
name = "stage"
label = "Stage"
field_type = "picklist"
options = [{{ value = "open", label = "Open" }}, {{ value = "done", label = "Done" }}]

[[objects.fields]]
name = "due"
label = "Due"
field_type = "date"

[[objects.fields]]
name = "parent"
label = "Parent"
field_type = "lookup"
reference_object = "example.work:task"

[[objects.related_actions]]
{action}
"#
                ),
            )
        };
        let valid = r#"field = "about"
name = "log_work"
label = "Log work"
fields = ["name", "example.work:note"]
presets = { "example.work:stage" = "done", "example.work:due" = "2026-11-10", "name" = "Work" }"#;
        let parsed = manifest(valid).expect("a valid related action");
        assert_eq!(parsed.objects[0].related_actions[0].presets.len(), 3);
        let refused = |change: &str| object_reason(manifest(change));
        assert!(
            refused(&valid.replace("field = \"about\"", "field = \"note\"")).contains("related-to")
        );
        assert!(
            refused(&valid.replace("field = \"about\"", "field = \"nope\"")).contains("related-to")
        );
        assert!(refused(&valid.replace("\"log_work\"", "\"Log work\"")).contains("name"));
        assert!(refused(&valid.replace("label = \"Log work\"", "label = \"\"")).contains("label"));
        assert!(
            refused(&valid.replace("\"example.work:note\"]", "\"example.work:nope\"]"))
                .contains("fields")
        );
        assert!(refused(&valid.replace("\"example.work:note\"]", "\"note\"]")).contains("fields"));
        assert!(
            refused(&valid.replace("\"example.work:note\"]", "\"example.work:about\"]"))
                .contains("current record")
        );
        assert!(refused(
            &valid.replace("fields = [\"name\", \"example.work:note\"]", "fields = []")
        )
        .contains("1 to 20"));
        assert!(refused(&valid.replace("\"done\"", "\"closed\"")).contains("constant"));
        assert!(refused(&valid.replace("\"2026-11-10\"", "\"10/11/2026\"")).contains("constant"));
        assert!(refused(&valid.replace("\"2026-11-10\"", "7")).contains("constant"));
        assert!(refused(&valid.replace(
            "\"name\" = \"Work\"",
            "\"example.work:note\" = \"far too long a note\""
        ))
        .contains("constant"));
        assert!(refused(&valid.replace(
            "\"name\" = \"Work\"",
            "\"example.work:parent\" = \"tsk0000000001\""
        ))
        .contains("constant"));
        assert!(refused(&valid.replace(
            "\"name\" = \"Work\"",
            "\"example.work:about\" = \"tsk0000000001\""
        ))
        .contains("current record"));
        assert!(
            refused(&valid.replace("\"name\" = \"Work\"", "\"example.work:nope\" = \"x\""))
                .contains("presets")
        );
        let twice = format!("{valid}\n\n[[objects.related_actions]]\n{valid}");
        assert!(refused(&twice).contains("duplicate related action"));
        // Unknown keys are refused rather than ignored.
        assert!(matches!(
            manifest(&format!("{valid}\nkind = \"update\"")),
            Err(ManifestError::Parse(_))
        ));
    }

    #[test]
    fn calendar_fields_are_validated_when_the_manifest_is_read() {
        let manifest = |calendar: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    r#"{TASK}{calendar}

[[objects.fields]]
name = "starts"
label = "Starts"
field_type = "date_time"

[[objects.fields]]
name = "ends"
label = "Ends"
field_type = "date_time"

[[objects.fields]]
name = "due"
label = "Due"
field_type = "date"

[[objects.fields]]
name = "note"
label = "Note"
field_type = "text"
"#
                ),
            )
        };
        let parsed = manifest("calendar_start = \"starts\"\ncalendar_end = \"ends\"")
            .expect("a start and an end");
        let object = &parsed.objects[0];
        assert_eq!(object.calendar_start.as_deref(), Some("starts"));
        assert_eq!(object.calendar_end.as_deref(), Some("ends"));
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&parsed).expect("json"))
                .expect("round trip");
        assert_eq!(round_trip.objects, parsed.objects);
        // A date start shows an all-day entry; the end is optional.
        let all_day = manifest("calendar_start = \"due\"").expect("a date start");
        assert_eq!(all_day.objects[0].calendar_end, None);

        for wrong in ["note", "missing"] {
            assert!(
                object_reason(manifest(&format!("calendar_start = \"{wrong}\"")))
                    .contains("calendar_start"),
                "{wrong}"
            );
        }
        for wrong in [
            // An end needs a start,
            "calendar_end = \"ends\"",
            // of the same type,
            "calendar_start = \"due\"\ncalendar_end = \"ends\"",
            // and is another field.
            "calendar_start = \"starts\"\ncalendar_end = \"starts\"",
            "calendar_start = \"starts\"\ncalendar_end = \"note\"",
        ] {
            assert!(
                object_reason(manifest(wrong)).contains("calendar_end"),
                "{wrong}"
            );
        }
    }

    #[test]
    fn paths_and_outcomes_are_validated_when_the_manifest_is_read() {
        let manifest = |path_field: &str, stage_options: &str, tag_options: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    r#"{TASK}path_field = "{path_field}"

[[objects.fields]]
name = "stage"
label = "Stage"
field_type = "picklist"
options = {stage_options}

[[objects.fields]]
name = "tags"
label = "Tags"
field_type = "multi_picklist"
options = {tag_options}

[[objects.fields]]
name = "note"
label = "Note"
field_type = "text"
"#
                ),
            )
        };
        let stages = r#"[{ value = "open", label = "Open", weight = 10 }, { value = "won", label = "Won", outcome = "positive", weight = 100 }, { value = "lost", label = "Lost", outcome = "negative", weight = 0 }]"#;
        let tags = r#"[{ value = "vip", label = "VIP" }]"#;
        let parsed = manifest("stage", stages, tags).expect("a path with outcomes");
        let object = &parsed.objects[0];
        assert_eq!(object.path_field.as_deref(), Some("stage"));
        let won = &object.fields[0].options[1];
        assert_eq!(won.outcome, crate::objects::ObjectOptionOutcome::Positive);
        assert_eq!(won.weight, Some(100));
        assert_eq!(
            object.fields[0].options[0].outcome,
            crate::objects::ObjectOptionOutcome::Open,
            "open is the default"
        );
        // Stored manifests read back with their outcomes and weights.
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&parsed).expect("json"))
                .expect("round trip");
        assert_eq!(round_trip.objects, parsed.objects);

        for wrong in ["tags", "note", "missing"] {
            assert!(
                object_reason(manifest(wrong, stages, tags)).contains("path_field"),
                "{wrong}"
            );
        }
        assert!(object_reason(manifest(
            "stage",
            r#"[{ value = "open", label = "Open", weight = 101 }]"#,
            tags
        ))
        .contains("weight"));
        assert!(object_reason(manifest(
            "stage",
            stages,
            r#"[{ value = "done", label = "Done", outcome = "positive" }]"#
        ))
        .contains("outcome"));
        assert!(
            manifest(
                "stage",
                r#"[{ value = "x", label = "X", outcome = "maybe" }]"#,
                tags
            )
            .is_err(),
            "an unknown outcome"
        );
    }

    #[test]
    fn timelines_are_validated_when_the_manifest_is_read() {
        let manifest = |timeline: &str| {
            objects_manifest(
                "example.work",
                &format!(
                    r#"{TASK}
[[objects.fields]]
name = "about"
label = "About"
field_type = "related_to"

[[objects.fields]]
name = "parent"
label = "Parent"
field_type = "lookup"
reference_object = "example.work:task"

[[objects.fields]]
name = "note"
label = "Note"
field_type = "text"

[[objects.fields]]
name = "stage"
label = "Stage"
field_type = "picklist"
indexed = true
options = [{{ value = "open", label = "Open" }}, {{ value = "done", label = "Done" }}]

[[objects.fields]]
name = "kind"
label = "Kind"
field_type = "picklist"
options = [{{ value = "open", label = "Open" }}]

[[objects.fields]]
name = "due"
label = "Due"
field_type = "date"
indexed = true

[[objects.fields]]
name = "at"
label = "At"
field_type = "date_time"
indexed = true

[[objects.fields]]
name = "loose"
label = "Loose"
field_type = "date"

[objects.timeline]
{timeline}
"#
                ),
            )
        };
        let valid = r#"through = ["about", "parent"]
date = "due"
open = { field = "stage", equals = "open" }"#;
        let parsed = manifest(valid).expect("a valid timeline");
        let timeline = parsed.objects[0].timeline.as_ref().expect("timeline");
        assert_eq!(timeline.through, ["about", "parent"]);
        manifest("through = [\"about\"]\ndate = \"at\"\nopen = \"upcoming\"")
            .expect("an upcoming timeline");
        manifest("through = [\"about\"]\ndate = \"due\"").expect("a timeline with no open records");
        let refused = |change: &str| object_reason(manifest(change));
        assert!(refused(&valid.replace("[\"about\", \"parent\"]", "[]")).contains("1 to 5"));
        assert!(refused(&valid.replace(
            "[\"about\", \"parent\"]",
            "[\"about\", \"parent\", \"about\"]"
        ))
        .contains("once"));
        let six = format!("[{}]", ["\"about\""; 6].join(", "));
        assert!(refused(&valid.replace("[\"about\", \"parent\"]", &six)).contains("1 to 5"));
        assert!(
            refused(&valid.replace("\"parent\"]", "\"note\"]")).contains("lookup or related-to")
        );
        assert!(
            refused(&valid.replace("\"parent\"]", "\"nope\"]")).contains("lookup or related-to")
        );
        assert!(refused(&valid.replace("date = \"due\"", "date = \"note\""))
            .contains("date or date-time"));
        assert!(refused(&valid.replace("date = \"due\"", "date = \"nope\""))
            .contains("date or date-time"));
        assert!(refused(&valid.replace("date = \"due\"", "date = \"loose\"")).contains("indexed"));
        assert!(refused(&valid.replace("\"stage\"", "\"note\"")).contains("picklist"));
        assert!(
            refused(&valid.replace("equals = \"open\"", "equals = \"closed\"")).contains("options")
        );
        assert!(refused(&valid.replace("\"stage\"", "\"kind\"")).contains("indexed"));
        // Anything else is refused rather than ignored.
        for wrong in [
            valid.replace(
                "open = { field = \"stage\", equals = \"open\" }",
                "open = \"later\"",
            ),
            format!("{valid}\nkind = \"calls\""),
            valid.replace("equals", "is"),
        ] {
            assert!(
                matches!(manifest(&wrong), Err(ManifestError::Parse(_))),
                "{wrong}"
            );
        }
        // Stored manifests are JSON and read back unchanged.
        let round_trip: Manifest =
            serde_json::from_value(serde_json::to_value(&parsed).expect("json"))
                .expect("stored manifests read back");
        assert_eq!(round_trip.objects, parsed.objects);
    }

    /// Original, as a plugin would declare it (ADR 0047 §1).
    const THEME: &str = r##"
[[themes]]
name = "original"
label = "Original"
description = "The forest-green tile, the glow of the bulb and the violet elephant."
type = { display = "plus_jakarta_sans", text = "plus_jakarta_sans", display_weight = 800 }
shape = { control = 12, card = 16, hero = 22 }
density = "comfortable"
motion = "gentle"
ornament = "elephant"

[themes.light]
canvas = "#ffffff"
surface = "#f6f8f6"
surface_muted = "#e4ece7"
text = "#0f1f19"
text_muted = "#4b5b54"
line = "#d6e0da"
line_strong = "#6e7f77"
primary = "#0b4f3a"
on_primary = "#ffffff"
hero = "#0b4f3a"
on_hero = "#fff6dc"
link = "#5b3fb0"
positive = "#1a7a4f"
positive_text = "#136641"
caution = "#c98a1a"
caution_text = "#7a5200"
danger = "#b42318"
danger_text = "#9b1c14"
rail = "#0b4f3a"
on_rail = "#ffffff"

[themes.dark]
canvas = "#0b1612"
surface = "#12211b"
surface_muted = "#1b2e26"
text = "#eef5f1"
text_muted = "#a7bab1"
line = "#26392f"
line_strong = "#6f8679"
primary = "#f8e3b8"
on_primary = "#0b1612"
hero = "#0b4f3a"
on_hero = "#fff6dc"
link = "#b8a4f0"
positive = "#4fd39a"
positive_text = "#79e0b3"
caution = "#f8c46b"
caution_text = "#f9d28e"
danger = "#ff8a80"
danger_text = "#ffb4ab"
rail = "#06100c"
on_rail = "#ffffff"
"##;

    #[test]
    fn themes_are_validated_when_the_manifest_is_read() {
        let parsed =
            Manifest::parse_toml(&base_manifest(THEME)).expect("Original is a valid theme");
        assert_eq!(parsed.themes.len(), 1);
        assert_eq!(parsed.themes[0].label, "Original");
        let stored = serde_json::to_value(&parsed).expect("json");
        assert_eq!(stored["themes"][0]["type"]["display"], "plus_jakarta_sans");
        assert_eq!(stored["themes"][0]["dark"]["primary"], "#f8e3b8");
        let round_trip: Manifest =
            serde_json::from_value(stored).expect("stored manifests read back");
        assert_eq!(round_trip.themes, parsed.themes);
        let none = Manifest::parse_toml(&base_manifest("")).expect("no themes");
        assert!(serde_json::to_value(&none)
            .expect("json")
            .get("themes")
            .is_none());

        let refused = |themes: &str| match Manifest::parse_toml(&base_manifest(themes)) {
            Err(ManifestError::InvalidTheme { theme, reason }) => format!("{theme}: {reason}"),
            other => panic!("expected a theme error, got {other:?}"),
        };
        // The audit's field border (ADR 0047): refused with the pair and its ratio.
        assert_eq!(
            refused(&THEME.replace("line_strong = \"#6e7f77\"", "line_strong = \"#bac1c7\"")),
            "original: contrast at light.line_strong:canvas (1.82:1)"
        );
        assert_eq!(
            refused(&THEME.replace("ornament = \"elephant\"", "ornament = \"skull\"")),
            "original: unknown_ornament at ornament"
        );
        // At most eight a plugin, each named once.
        let nine: String = (0..9)
            .map(|index| THEME.replace("name = \"original\"", &format!("name = \"theme_{index}\"")))
            .collect();
        assert_eq!(refused(&nine), "themes: too_many (at most 8)");
        assert_eq!(
            refused(&format!("{THEME}{THEME}")),
            "original: invalid_name at name (declared twice)"
        );
        // A theme is data only: a key the contract does not know is refused when the manifest is parsed.
        let styled = THEME.replace(
            "motion = \"gentle\"",
            "motion = \"gentle\"\ncss = \"body { display: none }\"",
        );
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&styled)),
            Err(ManifestError::Parse(_))
        ));
    }

    /// The first-party themes (ADR 0047 §10): Tuga, Mãe and Avó, keeping
    /// their Portuguese names, each passing the validator by day and at night.
    #[test]
    fn the_first_party_themes_plugin_declares_its_six_themes() {
        let manifest = Manifest::parse_toml(include_str!("../../../plugins/themes/plugin.toml"))
            .expect("the themes plugin is valid");
        assert_eq!(manifest.id, "platform.themes");
        assert!(manifest.objects.is_empty());
        let themes: Vec<(&str, &str)> = manifest
            .themes
            .iter()
            .map(|theme| (theme.name.as_str(), theme.label.as_str()))
            .collect();
        assert_eq!(
            themes,
            [
                ("tuga", "Tuga"),
                ("mae", "Mãe"),
                ("avo", "Avó"),
                ("hi_vis", "Hi-vis"),
                ("azulejo", "Azulejo"),
                ("night_shift", "Night shift")
            ]
        );
        let ornaments: Vec<&str> = manifest
            .themes
            .iter()
            .map(|theme| theme.ornament.as_str())
            .collect();
        assert_eq!(
            ornaments,
            ["flag", "petals", "stitch", "stripes", "tiles", "rings"]
        );
        // Each passes the validator, contrast included, by day and at night.
        for theme in &manifest.themes {
            assert_eq!(
                crate::themes::validate_theme(theme),
                Ok(()),
                "{}",
                theme.name
            );
        }
    }

    #[test]
    fn arrival_prompts_are_validated_when_the_manifest_is_read() {
        const PROMPT: &str = r#"
[[objects]]
name = "site"
label = "Site"
plural_label = "Sites"
key_prefix = "sit"

[[objects.fields]]
name = "address"
label = "Address"
field_type = "address"

[[objects]]
name = "task"
label = "Task"
plural_label = "Tasks"
key_prefix = "tsk"

[[objects.fields]]
name = "site"
label = "Site"
field_type = "lookup"
reference_object = "platform.contacts:site"

[[objects.fields]]
name = "address"
label = "Address"
field_type = "address"

[[objects.fields]]
name = "starts_at"
label = "Starts at"
field_type = "date_time"

[[objects.fields]]
name = "ends_at"
label = "Ends at"
field_type = "date_time"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open", default = true }, { value = "started", label = "Started" }]

[[objects.fields]]
name = "notes"
label = "Notes"
field_type = "long_text"

[[objects.quick_actions]]
name = "start"
label = "Start"
presets = { status = "started" }

[[objects.quick_actions]]
name = "note"
label = "Note"
fields = ["notes"]

[[objects.quick_actions]]
name = "sure"
label = "Sure"
presets = { status = "started" }
confirm = true

[[arrival_prompts]]
name = "start_task"
object = "task"
action = "start"
starts = "starts_at"
ends = "ends_at"
address = ["address", "site.address"]

[arrival_prompts.question]
en = "Are you starting your next task?"
pt-PT = "Vai começar a próxima tarefa?"

[arrival_prompts.question_here]
en = "Are you starting a task here?"

[arrival_prompts.accept]
en = "Start task"

[arrival_prompts.decline]
en = "Not now"
"#;
        let parsed = Manifest::parse_toml(&base_manifest(PROMPT)).expect("the prompt is valid");
        assert_eq!(parsed.arrival_prompts.len(), 1);
        assert_eq!(parsed.arrival_prompts[0].address.len(), 2);
        // It is part of the manifest as stored and read back.
        let json = serde_json::to_value(&parsed).expect("json");
        assert_eq!(json["arrival_prompts"][0]["action"], "start");

        let refused = |from: &str, to: &str| {
            assert!(PROMPT.contains(from), "{from}");
            match Manifest::parse_toml(&base_manifest(&PROMPT.replacen(from, to, 1))) {
                Err(ManifestError::InvalidArrivalPrompt { reason, .. }) => reason,
                other => panic!("expected an arrival prompt error for {to}, got {other:?}"),
            }
        };
        assert!(refused("\"start_task\"", "\"Start task\"").contains("name"));
        assert!(refused("object = \"task\"", "object = \"nothing\"").contains("own objects"));
        assert!(refused("action = \"start\"", "action = \"finish\"").contains("quick actions"));
        // The prompt is the only question: no form, no second press.
        assert!(refused("action = \"start\"", "action = \"note\"").contains("values only"));
        assert!(refused("action = \"start\"", "action = \"sure\"").contains("values only"));
        assert!(refused("starts = \"starts_at\"", "starts = \"status\"").contains("date-and-time"));
        assert!(refused("ends = \"ends_at\"", "ends = \"starts_at\"").contains("another"));
        assert!(refused("[\"address\", \"site.address\"]", "[]").contains("1 to 3"));
        assert!(refused("\"site.address\"]", "\"address\"]").contains("each once"));
        assert!(refused("\"site.address\"]", "\"site.name\"]").contains("address field"));
        assert!(refused("\"site.address\"]", "\"notes\"]").contains("address field"));
        assert!(refused("en = \"Start task\"", "pt-PT = \"Começar\"").contains("given in en"));
        assert!(refused("en = \"Not now\"", "en = \"Not\\nnow\"").contains("plain"));
        let twice = format!(
            "{PROMPT}{}",
            &PROMPT[PROMPT.find("[[arrival_prompts]]").expect("the prompt")..]
        );
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&twice)),
            Err(ManifestError::InvalidArrivalPrompt { reason, .. }) if reason.contains("duplicate")
        ));
    }

    #[test]
    fn progress_activities_are_validated_when_the_manifest_is_read() {
        const ACTIVITY: &str = r#"
[[objects]]
name = "task"
label = "Task"
plural_label = "Tasks"
key_prefix = "tsk"

[[objects.fields]]
name = "started_at"
label = "Started at"
field_type = "date_time"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open", default = true }, { value = "started", label = "Started" }]

[[objects.fields]]
name = "notes"
label = "Notes"
field_type = "long_text"

[[progress_activities]]
name = "task_in_progress"
object = "task"
when = { field = "status", values = ["started"] }
since = "started_at"

[progress_activities.label]
en = "Task in progress"
pt-PT = "Tarefa em curso"

[progress_activities.setting]
en = "Show the task in progress on the lock screen"
"#;
        let parsed = Manifest::parse_toml(&base_manifest(ACTIVITY)).expect("the activity is valid");
        assert_eq!(parsed.progress_activities.len(), 1);
        // It is part of the manifest as stored and read back.
        let json = serde_json::to_value(&parsed).expect("json");
        assert_eq!(json["progress_activities"][0]["since"], "started_at");
        assert_eq!(
            json["progress_activities"][0]["label"]["en"],
            "Task in progress"
        );

        let refused = |from: &str, to: &str| {
            assert!(ACTIVITY.contains(from), "{from}");
            match Manifest::parse_toml(&base_manifest(&ACTIVITY.replacen(from, to, 1))) {
                Err(ManifestError::InvalidProgressActivity { reason, .. }) => reason,
                other => panic!("expected an activity in progress error for {to}, got {other:?}"),
            }
        };
        assert!(refused("\"task_in_progress\"", "\"Task in progress\"").contains("name"));
        assert!(refused("object = \"task\"", "object = \"nothing\"").contains("own objects"));
        assert!(refused("field = \"status\"", "field = \"notes\"").contains("picklists"));
        assert!(refused("values = [\"started\"]", "values = [\"gone\"]").contains("values"));
        assert!(refused("values = [\"started\"]", "values = []").contains("1 to 50"));
        assert!(refused(
            "values = [\"started\"]",
            "values = [\"started\", \"started\"]"
        )
        .contains("each once"));
        assert!(refused("since = \"started_at\"", "since = \"status\"").contains("date-and-time"));
        // The words a lock screen shows take no argument, so they can name
        // no record, and they are short.
        assert!(
            refused("en = \"Task in progress\"", "en = \"Task for {client}\"")
                .contains("no argument")
        );
        assert!(refused(
            "pt-PT = \"Tarefa em curso\"",
            "pt-PT = \"Tarefa de {{record.name}}\""
        )
        .contains("no argument"));
        let long = format!("en = \"{}\"", "x".repeat(121));
        assert!(refused("en = \"Task in progress\"", &long).contains("120"));
        assert!(refused("en = \"Task in progress\"", "de = \"Aufgabe\"").contains("given in en"));
        assert!(refused(
            "en = \"Show the task in progress on the lock screen\"",
            "en = \"Show {name}\""
        )
        .contains("no argument"));
        // The words are the manifest's alone: a declaration has no key a
        // workspace's own text could be put under.
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&ACTIVITY.replacen(
                "since = \"started_at\"",
                "since = \"started_at\"\nlabel_override = \"x\"",
                1
            ))),
            Err(ManifestError::Parse(_))
        ));
        let block = &ACTIVITY[ACTIVITY
            .find("[[progress_activities]]")
            .expect("the activity")..];
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&format!("{ACTIVITY}{block}"))),
            Err(ManifestError::InvalidProgressActivity { reason, .. }) if reason.contains("duplicate")
        ));
        let three = format!(
            "{ACTIVITY}{}{}",
            block.replacen("task_in_progress", "second", 1),
            block.replacen("task_in_progress", "third", 1)
        );
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&three)),
            Err(ManifestError::InvalidProgressActivity { reason, .. }) if reason.contains("at most 2")
        ));
    }

    #[test]
    fn a_progress_activity_may_name_the_state_before_it() {
        const ACTIVITY: &str = r#"
[[objects]]
name = "task"
label = "Task"
plural_label = "Tasks"
key_prefix = "tsk"

[[objects.fields]]
name = "picked_up_at"
label = "Picked up at"
field_type = "date_time"
indexed = true

[[objects.fields]]
name = "started_at"
label = "Started at"
field_type = "date_time"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open", default = true }, { value = "picked_up", label = "Picked up" }, { value = "started", label = "Started" }]

[[objects.fields]]
name = "size"
label = "Size"
field_type = "picklist"
options = [{ value = "picked_up", label = "Small", default = true }]

[[progress_activities]]
name = "task_in_progress"
object = "task"
when = { field = "status", values = ["started"] }
since = "started_at"

[progress_activities.label]
en = "Task in progress"

[progress_activities.setting]
en = "Show the task you picked up or started on the lock screen"

[progress_activities.earlier]
when = { field = "status", values = ["picked_up"] }
since = "picked_up_at"

[progress_activities.earlier.label]
en = "Task picked up"
"#;
        let parsed = Manifest::parse_toml(&base_manifest(ACTIVITY)).expect("both states");
        let earlier = parsed.progress_activities[0]
            .earlier
            .as_ref()
            .expect("the state before");
        assert_eq!(earlier.since, "picked_up_at");
        assert_eq!(earlier.when.values, ["picked_up"]);
        assert_eq!(earlier.label["en"], "Task picked up");
        // About when the member arrives is the plugin's to word, or to leave.
        assert_eq!(earlier.arrival, None);
        let arrival = |text: &str| {
            let words = format!("[progress_activities.earlier.arrival]\nen = \"{text}\"\n");
            Manifest::parse_toml(&base_manifest(&format!("{ACTIVITY}\n{words}")))
        };
        let worded = arrival("There about {time}").expect("an arrival");
        let earlier = worded.progress_activities[0]
            .earlier
            .as_ref()
            .expect("both");
        assert!(earlier
            .arrival
            .as_ref()
            .is_some_and(|texts| texts.len() == 1));
        arrival("There soon").expect_err("no time in it");
        // Stored and read back as declared; without one, nothing is added.
        let json = serde_json::to_value(&parsed).expect("json");
        let again: Manifest = serde_json::from_value(json).expect("read back");
        assert_eq!(again.progress_activities, parsed.progress_activities);
        let alone = &ACTIVITY[..ACTIVITY
            .find("[progress_activities.earlier]")
            .expect("the state before")];
        let alone = Manifest::parse_toml(&base_manifest(alone)).expect("one state");
        let json = serde_json::to_value(&alone).expect("json");
        assert!(json["progress_activities"][0].get("earlier").is_none());

        let start = ACTIVITY
            .find("[progress_activities.earlier]")
            .expect("the state before");
        let refused = |from: &str, to: &str| {
            let (before, block) = ACTIVITY.split_at(start);
            assert!(block.contains(from), "{from}");
            let toml = format!("{before}{}", block.replacen(from, to, 1));
            match Manifest::parse_toml(&base_manifest(&toml)) {
                Err(ManifestError::InvalidProgressActivity { reason, .. }) => reason,
                other => panic!("expected a refusal for {to}, got {other:?}"),
            }
        };
        assert!(refused("[\"picked_up\"]", "[\"gone\"]").contains("1 to 50"));
        // One record is in one of the two, never in both.
        assert!(refused("[\"picked_up\"]", "[\"started\"]").contains("in one state"));
        assert!(refused("field = \"status\"", "field = \"size\"").contains("same picklist"));
        assert!(refused("\"picked_up_at\"", "\"status\"").contains("date-and-time"));
        // The last to enter it is asked for first, which needs the index.
        assert!(refused("\"picked_up_at\"", "\"started_at\"").contains("indexed"));
        assert!(refused("en = \"Task picked up\"", "en = \"For {client}\"").contains("no argument"));
        assert!(refused("en = \"Task picked up\"", "de = \"Aufgabe\"").contains("given in en"));
    }

    #[test]
    fn reminders_are_validated_when_the_manifest_is_read() {
        const REMINDER: &str = r##"
[[objects]]
name = "task"
label = "Task"
plural_label = "Tasks"
key_prefix = "tsk"

[[objects.fields]]
name = "due_at"
label = "Due at"
field_type = "date_time"
indexed = true

[[objects.fields]]
name = "seen_at"
label = "Seen at"
field_type = "date_time"

[[objects.fields]]
name = "status"
label = "Status"
field_type = "picklist"
options = [{ value = "open", label = "Open", default = true }, { value = "done", label = "Done" }]

[[objects.fields]]
name = "notes"
label = "Notes"
field_type = "long_text"

[[reminders]]
name = "next_task"
object = "task"
before = "due_at"
when = { field = "status", values = ["open"] }

[reminders.text]
en = "{minutes, plural, one {A task is due in # minute} other {A task is due in # minutes}}"

[reminders.setting]
en = "Remind me before my next task"
"##;
        let parsed = Manifest::parse_toml(&base_manifest(REMINDER)).expect("the reminder is valid");
        assert_eq!(parsed.reminders.len(), 1);
        assert_eq!(
            parsed.reminders[0].notice("en", 15).as_deref(),
            Some("A task is due in 15 minutes")
        );
        // It is part of the manifest as stored and read back.
        let json = serde_json::to_value(&parsed).expect("json");
        assert_eq!(json["reminders"][0]["before"], "due_at");

        let refused = |from: &str, to: &str| {
            assert!(REMINDER.contains(from), "{from}");
            match Manifest::parse_toml(&base_manifest(&REMINDER.replacen(from, to, 1))) {
                Err(ManifestError::InvalidReminder { reason, .. }) => reason,
                other => panic!("expected a reminder error for {to}, got {other:?}"),
            }
        };
        assert!(refused("\"next_task\"", "\"Next task\"").contains("name"));
        assert!(refused("object = \"task\"", "object = \"nothing\"").contains("own objects"));
        assert!(refused("field = \"status\"", "field = \"notes\"").contains("picklists"));
        assert!(refused("values = [\"open\"]", "values = [\"gone\"]").contains("values"));
        assert!(refused("values = [\"open\"]", "values = []").contains("1 to 50"));
        assert!(refused("before = \"due_at\"", "before = \"status\"").contains("date-and-time"));
        // The device reads them in order of that time, which needs an index.
        assert!(refused("before = \"due_at\"", "before = \"seen_at\"").contains("indexed"));
        // The words take the minutes and nothing else, so they can name no
        // record.
        assert!(refused("in # minutes", "at {client} in # minutes").contains("no other argument"));
        assert!(refused("in # minutes", "at {{record.name}} in # minutes")
            .contains("no other argument"));
        assert!(refused("before my next task", "before {client}").contains("no argument"),);
        // The words are the manifest's alone: a declaration has no key a
        // workspace's own text could be put under.
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&REMINDER.replacen(
                "before = \"due_at\"",
                "before = \"due_at\"\ntext_override = \"x\"",
                1
            ))),
            Err(ManifestError::Parse(_))
        ));
        let block = &REMINDER[REMINDER.find("[[reminders]]").expect("the reminder")..];
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&format!("{REMINDER}{block}"))),
            Err(ManifestError::InvalidReminder { reason, .. }) if reason.contains("duplicate")
        ));
        let three = format!(
            "{REMINDER}{}{}",
            block.replacen("next_task", "second", 1),
            block.replacen("next_task", "third", 1)
        );
        assert!(matches!(
            Manifest::parse_toml(&base_manifest(&three)),
            Err(ManifestError::InvalidReminder { reason, .. }) if reason.contains("at most 2")
        ));
    }
}
