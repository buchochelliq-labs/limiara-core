//! Dashboard cards for one member (ADR 0041 §5).
//!
//! A plugin's manifest may declare cards (`[[dashboard_cards]]`, see
//! `plugin_contract::cards`) and an app may list them for its Today home.
//! A card grants nothing: the engine offers and answers it as the member
//! who asks, through the same query path every read takes.
//!
//! - **A card is offered only when its query plans for the member.** Every
//!   object it reads must be readable and in service, and every field it
//!   selects, filters, sorts or groups on readable under field-level
//!   security: a hidden field fails planning exactly like an unknown one,
//!   so the card is left out, never run with the condition dropped. A
//!   report card needs its report visible to the member (ADR 0027) and the
//!   report's query to plan for them too.
//! - **Answers come from the normal query path**, so sharing applies: a
//!   list shows, and a count counts, only records the member can open.
//! - **A count card's comparison is part of the card.** Its query plans
//!   and runs as the member exactly like the card's own; a comparison the
//!   member cannot plan (a hidden field, say) leaves the whole card out,
//!   and one that fails when answered makes the card missing, so the
//!   answer never says why.
//! - **A card the member cannot use is missing**: answering one is
//!   [`ObjectError::NotFound`], exactly as for a card that does not exist.
//!
//! `$me` (ADR 0019) is the member asking, never whoever installed the
//! plugin.

use crate::app_cards::{app_plugin, AppReportCard, WORKSPACE_CARD_PREFIX};
use crate::model::{FieldDefinition, FieldType, ObjectDefinition};
use crate::query::parse::{self, Aggregate, Path, SelectItem};
use crate::query::{PreparedQuery, QueryColumn, QueryRequest};
use crate::record_calls::{declared_numbers, RecordCall};
use crate::record_paths::{Readable, Reads};
use crate::record_places::{AddressPath, PlaceAddress};
use crate::service::ObjectService;
use crate::{ObjectAccess, ObjectError, ObjectTx, Report, ReportVisibility};
use plugin_contract::calls::CallNumberDecl;
use plugin_contract::cards::{CARD_STANDARD_FIELDS, MAX_CARD_RECORDS};

/// The most rows a report card answers: enough for its chart, where a
/// list card shows ten; the card links to the whole report.
pub const MAX_REPORT_CARD_ROWS: u16 = 50;
use plugin_contract::{
    AppItem, CardCompareDecl, CardPresentation, CardRef, DashboardCardDecl, Manifest,
};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use uuid::Uuid;

fn is_true(value: &bool) -> bool {
    *value
}

/// A card as one member may use it: what the shell needs to place it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedCard {
    /// `<plugin>:<name>`, what `GET .../dashboard-cards/{id}` answers.
    pub id: String,
    pub plugin: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `list`, `count`, `next` or `report`.
    pub presentation: &'static str,
    /// Where the card's heading links; `None` when the member cannot open
    /// its target.
    pub route: Option<String>,
    /// A saved report the workspace added (`crate::app_cards`), not one
    /// a plugin declares.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub workspace: bool,
    /// A widget the member made themselves (`crate::personal_widgets`),
    /// which only they see.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub personal: bool,
    /// Whether the card plans for the member now. Only a member's own
    /// widget is ever listed when it does not, so they can delete it; it
    /// answers nothing.
    #[serde(skip_serializing_if = "is_true")]
    pub available: bool,
    /// The saved report a `report` card shows, which its heading need not
    /// link to; kept to tell which reports an app's cards already show.
    #[serde(skip)]
    pub report: Option<Uuid>,
}

/// One field shown beside a record's name.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardField {
    /// The field's API name.
    pub key: String,
    /// Its label as it is now.
    pub label: String,
    pub value: Value,
}

/// A record a `list` or `next` card shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardRecord {
    pub id: String,
    pub name: Value,
    pub route: String,
    pub fields: Vec<CardField>,
    /// For `next`: the record's first address the member can read, when
    /// it has one, so the shell can offer Open in Maps and Directions. For
    /// a `list` with a map: the address its map reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<Value>,
    /// For `next`: the record's version, which its quick actions and an
    /// edit expect.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    /// For `next`: who the card's Call dials, as the record's own page does
    /// (`crate::record_calls`), when the member may read a number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<RecordCall>,
    /// For `next`, and a `list` with a map: the fields the card shows
    /// through one of the record's lookups, read as the member; those they
    /// may not read are left out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub through: Vec<CardThroughField>,
    /// For a `list` with a map: when the record is, and how far along.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<CardRecordOnMap>,
}

/// What a map and its list say of one record beside its name and address:
/// the values of the fields [`CardMap`] names.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardRecordOnMap {
    pub starts: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ends: Option<Value>,
    pub status: Value,
}

/// How a `list` card's records are shown on a map: their object and its
/// fields, by API name. A card has one only for a member who may read the
/// address, the start and the status; an end they may not read is left out.
/// `address` is a key for [`ObjectService::record_places`], which also says
/// what stands in for a record's own empty address; pages hand it back as
/// it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CardMap {
    pub object: String,
    pub address: String,
    pub starts: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ends: Option<String>,
    pub status: String,
}

/// A `list` card's map, where its records are, and what it shows through
/// one of their lookups.
#[derive(Debug, Clone)]
pub(crate) struct MapPlan {
    map: CardMap,
    address: PlaceAddress,
    through: Option<ThroughPlan>,
}

/// Fields of the record a lookup points at, by API names, and the paths
/// read from that record before some of them.
#[derive(Debug, Clone)]
pub(crate) struct ThroughPlan {
    lookup: String,
    fields: Vec<String>,
    prefer: BTreeMap<String, Vec<String>>,
}

/// What a card reads through its record's lookup, by API names.
fn through_plan(decl: &DashboardCardDecl, plugin: &str) -> Option<ThroughPlan> {
    let through = decl.through.as_ref()?;
    let name = |short: &String| format!("{plugin}:{short}");
    Some(ThroughPlan {
        lookup: name(&through.lookup),
        fields: through.fields.iter().map(name).collect(),
        prefer: through
            .prefer
            .iter()
            .map(|(key, paths)| (name(key), paths.clone()))
            .collect(),
    })
}

/// The address a card shows while its record's own is empty.
fn fallback(decl: &DashboardCardDecl, plugin: &str) -> Option<AddressPath> {
    let path = decl.address_fallback.as_deref()?;
    Some(AddressPath::declared(plugin, path))
}

/// The address a `next` card shows of its record: the object's first address
/// field, its own plugin's before any added since. Hidden from the member,
/// it shows none: an address in another field, or the one that stands in for
/// an empty one, may be another place.
fn next_address(
    decl: &DashboardCardDecl,
    definition: &ObjectDefinition,
    hidden: &std::collections::BTreeSet<String>,
) -> Option<PlaceAddress> {
    let plugin = namespace(&definition.api_name);
    let own = definition
        .fields
        .iter()
        .filter(|field| field.is_active() && field.field_type == FieldType::Address)
        .map(|field| field.api_name.as_str())
        .min_by_key(|name| namespace(name) != plugin)
        .filter(|name| !hidden.contains(*name))?;
    Some(PlaceAddress {
        own: own.to_owned(),
        fallback: fallback(decl, plugin),
    })
}

/// Whether a card shows a field as written: plain text.
fn plain_text(field: &FieldDefinition) -> bool {
    matches!(
        field.field_type,
        FieldType::Text | FieldType::LongText | FieldType::Email | FieldType::Phone
    )
}

/// The parts of `decl`'s map that `definition` has for a member from whom
/// `hidden` is hidden.
fn map_plan(
    decl: &DashboardCardDecl,
    definition: &ObjectDefinition,
    hidden: &std::collections::BTreeSet<String>,
) -> Option<MapPlan> {
    let map = decl.map.as_ref()?;
    let plugin = namespace(&definition.api_name);
    let readable = |short: &str, field_type: FieldType| {
        let key = format!("{plugin}:{short}");
        definition
            .field(&key)
            .is_some_and(|field| {
                field.is_active() && field.field_type == field_type && !hidden.contains(&key)
            })
            .then_some(key)
    };
    let address = PlaceAddress {
        own: readable(&map.address, FieldType::Address)?,
        fallback: fallback(decl, plugin),
    };
    Some(MapPlan {
        map: CardMap {
            object: definition.api_name.clone(),
            address: address.key(),
            starts: readable(&map.starts, FieldType::DateTime)?,
            ends: map
                .ends
                .as_deref()
                .and_then(|ends| readable(ends, FieldType::DateTime)),
            status: readable(&map.status, FieldType::Picklist)?,
        },
        address,
        through: through_plan(decl, plugin).filter(|through| {
            definition
                .field(&through.lookup)
                .is_some_and(|field| field.is_active() && !hidden.contains(&through.lookup))
        }),
    })
}

/// A field of the record a card's record points at.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardThroughField {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: &'static str,
    pub value: Value,
}

/// The most characters of a text a `next` card shows through its lookup;
/// a longer one is cut there and ends with an ellipsis, so the card stays
/// within a phone's screen.
pub const THROUGH_TEXT_MAX: usize = 280;

/// `text`, cut to [`THROUGH_TEXT_MAX`] characters.
fn cut(text: &str) -> String {
    let mut chars = text.chars();
    let mut cut: String = chars.by_ref().take(THROUGH_TEXT_MAX).collect();
    if chars.next().is_some() {
        cut.push('\u{2026}');
    }
    cut
}

/// An update quick action a `next` card offers on its record: offered on
/// it now, and one the member may run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardAction {
    pub name: String,
    pub label: String,
    /// The fields its form asks for, beyond what it sets itself.
    pub fields: Vec<CardActionField>,
    /// It always asks for a second press before it runs.
    pub confirm: bool,
    /// Whether the action prepares a message for the member to send from
    /// their own phone once it has run (ADR 0041 §9).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub message: bool,
}

/// The way to a `next` card's record: the member ran the action that starts
/// it, and the record still says so (ADR 0041 §10, "On the way").
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardJourney {
    /// The record's object.
    pub object: String,
    /// The quick action that started it.
    pub action: String,
    /// The key of the address the member travels to, as a list card's map
    /// gives one: the record's own field and what stands in for it.
    pub address: String,
    /// That address, as the member reads it, when there is one to show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Value>,
    /// Whether that action prepares a message, which the member may send
    /// again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub message: bool,
    /// The action that takes it back, when it is offered on the record and
    /// the member may run it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub undo: Option<CardAction>,
}

/// A field a card's quick action asks for.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardActionField {
    pub key: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: &'static str,
}

/// A `next` card's checklist: the items the member can read, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardChecklist {
    /// The items' object, which a tick updates.
    pub object: String,
    /// The boolean field a tick sets.
    pub done: String,
    pub items: Vec<CardChecklistItem>,
}

/// One item of a `next` card's checklist.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardChecklistItem {
    pub id: String,
    pub name: Value,
    pub done: bool,
    pub required: bool,
    pub version: i64,
    /// Whether the member may tick it.
    pub editable: bool,
}

/// A `next` card's checklist, by API names.
#[derive(Debug, Clone)]
pub(crate) struct ChecklistPlan {
    object: String,
    field: String,
    done: String,
    required: Option<String>,
    order: Option<String>,
    shown_when: Option<crate::OfferedWhen>,
}

/// What a `next` card adds to its record, by API names.
#[derive(Debug, Clone, Default)]
pub(crate) struct NextPlan {
    checklist: Option<ChecklistPlan>,
    /// The plugin that declares the card, whose actions it offers.
    plugin: String,
    /// The quick actions the card names, in its order.
    actions: Vec<String>,
    through: Option<ThroughPlan>,
    /// The numbers the card's Call tries, declared for its object.
    numbers: Vec<CallNumberDecl>,
    /// The first of `actions` that starts a journey, when the host's page
    /// can show one.
    journey: Option<JourneyPlan>,
}

/// A journey a card's action declares, by API names.
#[derive(Debug, Clone)]
struct JourneyPlan {
    action: String,
    /// Where it leads, by the rule the card's own address follows.
    address: PlaceAddress,
    undo: Option<String>,
}

/// The journey one of `decl`'s actions declares, of the plugin's own object
/// the card reads.
fn journey_plan(
    manifest: &Manifest,
    decl: &DashboardCardDecl,
    object: &str,
) -> Option<JourneyPlan> {
    let short = object
        .strip_prefix(manifest.id.as_str())?
        .strip_prefix(':')?;
    let declared = manifest.objects.iter().find(|one| one.name == short)?;
    decl.actions.iter().find_map(|name| {
        let action = declared
            .quick_actions
            .iter()
            .find(|action| &action.name == name)?;
        let journey = action.journey.as_ref()?;
        Some(JourneyPlan {
            action: action.name.clone(),
            address: PlaceAddress {
                own: format!("{}:{}", manifest.id, journey.address),
                fallback: fallback(decl, &manifest.id),
            },
            undo: journey.undo.clone(),
        })
    })
}

/// What [`ObjectService::next_extras`] found for a card's record.
#[derive(Default)]
struct NextExtras {
    actions: Vec<CardAction>,
    checklist: Option<CardChecklist>,
    journey: Option<CardJourney>,
}

/// The report a `report` card shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardReport {
    pub id: Uuid,
    pub name: String,
    pub chart: &'static str,
    pub label_column: Option<String>,
    pub value_column: Option<String>,
}

/// A count card's comparison period: its declared label and its count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CardCompare {
    pub label: String,
    pub count: i64,
}

/// The fields a card asks for when it runs `action`, beyond what the action
/// sets itself, if the card can draw and send them all: text and long text,
/// and the record's name. A field the member may not edit is left out, so
/// they run the action without it; an action asking for a field of another
/// type is not offered on the card, and stays on the record page.
fn card_action_fields(
    access: &ObjectAccess,
    object: &ObjectDefinition,
    action: &crate::QuickAction,
) -> Option<Vec<CardActionField>> {
    let mut fields = Vec::new();
    for key in &action.fields {
        if action.presets.contains_key(key) {
            continue;
        }
        if key == "name" {
            fields.push(CardActionField {
                key: key.clone(),
                label: standard_label("name").to_owned(),
                field_type: FieldType::Text.as_str(),
            });
            continue;
        }
        let field = object.field(key).filter(|field| field.is_active())?;
        if !access.field(field).edit {
            continue;
        }
        if !matches!(field.field_type, FieldType::Text | FieldType::LongText) {
            return None;
        }
        fields.push(CardActionField {
            key: key.clone(),
            label: field.label.clone(),
            field_type: field.field_type.as_str(),
        });
    }
    Some(fields)
}

/// What a card shows, by presentation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum CardBody {
    List {
        records: Vec<CardRecord>,
        /// How the same records are shown on a map, when the card declares
        /// one the member may see.
        #[serde(skip_serializing_if = "Option::is_none")]
        map: Option<CardMap>,
    },
    Count {
        count: i64,
        /// The card's comparison period, when it declares one.
        #[serde(skip_serializing_if = "Option::is_none")]
        compare: Option<CardCompare>,
    },
    Next {
        record: Option<Box<CardRecord>>,
        /// Up to three quick actions offered on the record.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        actions: Vec<CardAction>,
        /// The record's checklist, while the card shows one.
        #[serde(skip_serializing_if = "Option::is_none")]
        checklist: Option<CardChecklist>,
        /// The way to the record, while the member is on it.
        #[serde(skip_serializing_if = "Option::is_none")]
        journey: Option<Box<CardJourney>>,
    },
    Report {
        report: CardReport,
        columns: Vec<QueryColumn>,
        rows: Vec<Map<String, Value>>,
    },
}

/// One card answered for the member.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CardAnswer {
    #[serde(flatten)]
    pub card: ResolvedCard,
    #[serde(flatten)]
    pub body: CardBody,
}

/// A card that planned for the member, ready to answer.
pub(crate) enum Usable {
    Query {
        prepared: Box<PreparedQuery>,
        request: QueryRequest,
        page_size: u16,
        object: String,
        fields: Vec<(String, String)>,
        /// For a `next`: where its record is.
        address: Option<PlaceAddress>,
        /// For a `list`: the paths read before some of its fields.
        prefer: BTreeMap<String, Vec<String>>,
        /// For a `list`: how its records are shown on a map.
        map: Option<Box<MapPlan>>,
        compare: Option<Box<Comparison>>,
        next: Box<NextPlan>,
    },
    Report(Report),
}

/// A count card's comparison, planned for the member.
pub(crate) struct Comparison {
    label: String,
    prepared: PreparedQuery,
    request: QueryRequest,
}

/// Whether a parsed query only counts, without grouping.
fn counts_only(query: &parse::Query) -> bool {
    matches!(
        query.select.as_slice(),
        [SelectItem::Aggregate { call, .. }]
            if call.function == Aggregate::Count && call.argument.is_none()
    ) && query.group_by.is_empty()
}

/// The count a `COUNT()` query's first row holds.
fn first_count(rows: &[Map<String, Value>]) -> i64 {
    rows.first()
        .and_then(|row| row.values().next())
        .and_then(|value| value.as_i64().or_else(|| value.as_f64().map(|n| n as i64)))
        .unwrap_or(0)
}

fn owned_by(object: &ObjectDefinition, plugin: &str) -> bool {
    object.owner_plugin.as_deref() == Some(plugin)
}

/// The plugin an API name belongs to.
fn namespace(api_name: &str) -> &str {
    api_name.split_once(':').map_or("", |(plugin, _)| plugin)
}

/// Whether the plugin `manifest` may read `plugin`'s objects in a card:
/// its own, or a dependency's or optional dependency's.
fn may_read(manifest: &Manifest, plugin: &str) -> bool {
    plugin == manifest.id
        || manifest.dependencies.contains_key(plugin)
        || manifest.optional_dependencies.contains_key(plugin)
}

/// Errors that mean the card is not for this member, rather than a fault.
fn unusable<T>(error: ObjectError) -> Result<Option<T>, ObjectError> {
    match error {
        ObjectError::Validation(_) | ObjectError::NotFound | ObjectError::PermissionDenied => {
            Ok(None)
        }
        other => Err(other),
    }
}

fn standard_label(field: &str) -> &'static str {
    match field {
        "owner" => "Owner",
        "created_at" => "Created",
        "created_by" => "Created by",
        "updated_at" => "Last modified",
        "updated_by" => "Last modified by",
        _ => "Last activity",
    }
}

fn selects(query: &parse::Query, key: &str) -> bool {
    query.select.iter().any(|item| {
        matches!(item, SelectItem::Path { path, alias: None }
            if path.segments.len() == 1 && path.segments[0] == key)
    })
}

fn select(query: &mut parse::Query, key: &str) {
    if !selects(query, key) {
        query.select.push(SelectItem::Path {
            path: Path {
                segments: vec![key.to_owned()],
                position: query.from.position,
            },
            alias: None,
        });
    }
}

/// Finds a card among the plugins a workspace has.
fn find<'a>(
    plugins: &[&'a Manifest],
    card: &CardRef,
) -> Option<(&'a Manifest, &'a DashboardCardDecl)> {
    let manifest = plugins.iter().find(|manifest| manifest.id == card.plugin)?;
    let decl = manifest
        .dashboard_cards
        .iter()
        .find(|decl| decl.name == card.name)?;
    Some((manifest, decl))
}

/// What a resolution needs from the workspace, read once.
pub(crate) struct CardContext {
    access: ObjectAccess,
    /// Plugins with an object in service.
    serving: Vec<String>,
    /// Reports the member sees; empty when the host serves none.
    reports: Vec<Report>,
    serves_reports: bool,
    /// Reports the workspace added to apps; empty when the host serves
    /// no reports.
    app_cards: Vec<AppReportCard>,
}

impl ObjectService {
    pub(crate) async fn card_context(
        &self,
        tx: &mut dyn ObjectTx,
        serves_reports: bool,
    ) -> Result<CardContext, ObjectError> {
        let access = self.access(tx).await?;
        let serving = tx
            .list_objects()
            .await?
            .into_iter()
            .filter_map(|object| object.owner_plugin)
            .collect();
        let (reports, app_cards) = if serves_reports {
            let reports = tx
                .reports()
                .await?
                .into_iter()
                .filter(|report| self.sees(report))
                .collect();
            (reports, tx.app_report_cards().await?)
        } else {
            (Vec::new(), Vec::new())
        };
        Ok(CardContext {
            access,
            serving,
            reports,
            serves_reports,
            app_cards,
        })
    }

    fn visible_report<'c>(
        &self,
        context: &'c CardContext,
        plugin: &str,
        name: &str,
    ) -> Option<&'c Report> {
        context.reports.iter().find(|report| {
            report.owner_plugin.as_deref() == Some(plugin)
                && report.plugin_report.as_deref() == Some(name)
        })
    }

    /// Whether a report's query plans for the member.
    async fn report_plans(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        report: &Report,
    ) -> Result<bool, ObjectError> {
        let Ok(query) = parse::parse(&report.query) else {
            return Ok(false);
        };
        let request = QueryRequest {
            q: report.query.clone(),
            ..QueryRequest::default()
        };
        match self
            .prepare_query(tx, &context.access, &request, &query, None)
            .await
        {
            Ok(_) => Ok(true),
            Err(error) => unusable::<()>(error).map(|_| false),
        }
    }

    /// The card, ready to answer, when the member may use it.
    async fn usable_card(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        manifest: &Manifest,
        decl: &DashboardCardDecl,
    ) -> Result<Option<Usable>, ObjectError> {
        let serving = manifest.objects.is_empty() || context.serving.contains(&manifest.id);
        if !serving {
            return Ok(None);
        }
        if decl.presentation == CardPresentation::Report {
            if !context.serves_reports {
                return Ok(None);
            }
            let Some(name) = decl.report.as_deref() else {
                return Ok(None);
            };
            let Some(report) = self.visible_report(context, &manifest.id, name) else {
                return Ok(None);
            };
            if !self.report_plans(tx, context, report).await? {
                return Ok(None);
            }
            return Ok(Some(Usable::Report(report.clone())));
        }
        let readable = |definition: &ObjectDefinition, object: &str| {
            may_read(manifest, namespace(object)) && owned_by(definition, namespace(object))
        };
        self.usable_query(tx, context, Some(manifest), decl, &readable)
            .await
    }

    /// A `list`, `count` or `next` card's query, ready to answer, when it
    /// plans for the member. `readable` says whether the card may read the
    /// `FROM` object at all, before the member's own access is checked.
    pub(crate) async fn usable_query(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        manifest: Option<&Manifest>,
        decl: &DashboardCardDecl,
        readable: &(dyn Fn(&ObjectDefinition, &str) -> bool + Send + Sync),
    ) -> Result<Option<Usable>, ObjectError> {
        let Some(text) = decl.query.as_deref() else {
            return Ok(None);
        };
        let Ok(mut query) = parse::parse(text) else {
            return Ok(None);
        };
        let [object] = query.from.segments.as_slice() else {
            return Ok(None);
        };
        let object = object.clone();
        let Some(definition) = tx
            .object_by_api_name(&object)
            .await?
            .filter(|definition| readable(definition, &object))
        else {
            return Ok(None);
        };
        let aggregates = query
            .select
            .iter()
            .filter(|item| matches!(item, SelectItem::Aggregate { .. }))
            .count();
        let mut fields = Vec::new();
        let mut address = None;
        let mut map = None;
        let page_size = match decl.presentation {
            CardPresentation::Count => {
                if !counts_only(&query) {
                    return Ok(None);
                }
                1
            }
            CardPresentation::List | CardPresentation::Next => {
                if aggregates > 0 || !query.group_by.is_empty() {
                    return Ok(None);
                }
                // The name is always shown; the fields must be selected
                // as written, and readable, or the query fails to plan.
                select(&mut query, "name");
                let hidden = self.hidden_fields(tx, &context.access, &definition).await?;
                for key in &decl.fields {
                    if !selects(&query, key) {
                        return Ok(None);
                    }
                    let label = if CARD_STANDARD_FIELDS.contains(&key.as_str()) {
                        standard_label(key).to_owned()
                    } else {
                        match definition.field(key) {
                            Some(field) if !hidden.contains(key) => field.label.clone(),
                            _ => return Ok(None),
                        }
                    };
                    fields.push((key.clone(), label));
                }
                if decl.presentation == CardPresentation::Next {
                    address = next_address(decl, &definition, &hidden);
                    if let Some(address) = &address {
                        select(&mut query, &address.own);
                    }
                    1
                } else {
                    map = map_plan(decl, &definition, &hidden).map(Box::new);
                    if let Some(plan) = &map {
                        let fields = &plan.map;
                        for key in [&plan.address.own, &fields.starts, &fields.status]
                            .into_iter()
                            .chain(&fields.ends)
                            .chain(plan.through.as_ref().map(|through| &through.lookup))
                        {
                            select(&mut query, key);
                        }
                    }
                    MAX_CARD_RECORDS
                }
            }
            CardPresentation::Report => return Ok(None),
        };
        let request = QueryRequest {
            q: text.to_owned(),
            page_size: Some(page_size),
            ..QueryRequest::default()
        };
        let prepared = match self
            .prepare_query(tx, &context.access, &request, &query, None)
            .await
        {
            Ok(prepared) => prepared,
            Err(error) => return unusable(error),
        };
        let compare = match (&decl.compare, decl.presentation) {
            (None, _) => None,
            (Some(compare), CardPresentation::Count) => {
                // A member's own widget has no manifest: its label is theirs.
                let label = manifest.map_or_else(
                    || compare.label.trim().to_owned(),
                    |manifest| {
                        self.manifest_text(
                            manifest,
                            &format!("dashboard_cards.{}.compare.label", decl.name),
                            &compare.label,
                        )
                    },
                );
                match self
                    .comparison(tx, context, &object, compare, label)
                    .await?
                {
                    Some(comparison) => Some(Box::new(comparison)),
                    None => return Ok(None),
                }
            }
            // Only a count card compares; the manifest refuses the rest.
            (Some(_), _) => return Ok(None),
        };
        let checklist = match (&decl.checklist, decl.presentation) {
            (Some(checklist), CardPresentation::Next) => {
                let plugin = namespace(&object);
                let name = |short: &str| format!("{plugin}:{short}");
                Some(ChecklistPlan {
                    object: name(&checklist.object),
                    field: name(&checklist.field),
                    done: name(&checklist.done),
                    required: checklist.required.as_deref().map(name),
                    order: checklist.order.as_deref().map(name),
                    shown_when: checklist
                        .shown_when
                        .as_ref()
                        .map(|shown| crate::OfferedWhen {
                            field: name(&shown.field),
                            values: shown.values.clone(),
                        }),
                })
            }
            _ => None,
        };
        let next = if decl.presentation == CardPresentation::Next {
            let plugin = namespace(&object);
            NextPlan {
                checklist,
                plugin: plugin.to_owned(),
                actions: decl.actions.clone(),
                through: through_plan(decl, plugin),
                numbers: Vec::new(),
                journey: None,
            }
        } else {
            NextPlan::default()
        };
        Ok(Some(Usable::Query {
            prepared: Box::new(prepared),
            request,
            page_size,
            object,
            fields,
            address,
            prefer: decl.prefer.clone(),
            map,
            compare,
            next: Box::new(next),
        }))
    }

    /// A count card's comparison, when it plans for the member: a count
    /// over the card's own object, as the card's own query is.
    async fn comparison(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        object: &str,
        compare: &CardCompareDecl,
        label: String,
    ) -> Result<Option<Comparison>, ObjectError> {
        let Ok(query) = parse::parse(&compare.query) else {
            return Ok(None);
        };
        let same_object = matches!(query.from.segments.as_slice(), [from] if from == object);
        if !same_object || !counts_only(&query) {
            return Ok(None);
        }
        let request = QueryRequest {
            q: compare.query.clone(),
            page_size: Some(1),
            ..QueryRequest::default()
        };
        match self
            .prepare_query(tx, &context.access, &request, &query, None)
            .await
        {
            Ok(prepared) => Ok(Some(Comparison {
                label,
                prepared,
                request,
            })),
            Err(error) => unusable(error),
        }
    }

    /// Where a card's heading links, for the member.
    async fn card_route(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        manifest: &Manifest,
        decl: &DashboardCardDecl,
        usable: &Usable,
    ) -> Result<Option<String>, ObjectError> {
        let Some(target) = &decl.target else {
            return Ok(Some(match usable {
                Usable::Query { object, .. } => format!("/o/{object}"),
                Usable::Report(report) => format!("/reports/{}", report.id),
            }));
        };
        match target.as_item().resolve(&manifest.id) {
            Some(AppItem::Object { api_name, view }) => {
                let readable = tx
                    .object_by_api_name(&api_name)
                    .await?
                    .filter(|object| object.is_active() && owned_by(object, namespace(&api_name)))
                    .is_some_and(|object| context.access.for_object(object.id).read);
                Ok(readable.then(|| match view {
                    Some(view) => format!("/o/{api_name}?view={}", view.as_str()),
                    None => format!("/o/{api_name}"),
                }))
            }
            Some(AppItem::Report { plugin, name }) => {
                let Some(report) = self.visible_report(context, &plugin, &name) else {
                    return Ok(None);
                };
                Ok(self
                    .report_plans(tx, context, report)
                    .await?
                    .then(|| format!("/reports/{}", report.id)))
            }
            _ => Ok(None),
        }
    }

    fn resolved_card(
        &self,
        manifest: &Manifest,
        decl: &DashboardCardDecl,
        route: Option<String>,
        usable: &Usable,
    ) -> ResolvedCard {
        ResolvedCard {
            id: format!("{}:{}", manifest.id, decl.name),
            plugin: manifest.id.clone(),
            label: self.manifest_text(
                manifest,
                &format!("dashboard_cards.{}.label", decl.name),
                &decl.label,
            ),
            description: decl.description.as_ref().map(|text| {
                self.manifest_text(
                    manifest,
                    &format!("dashboard_cards.{}.description", decl.name),
                    text,
                )
            }),
            presentation: decl.presentation.as_str(),
            route,
            workspace: false,
            personal: false,
            available: true,
            report: match usable {
                Usable::Report(report) => Some(report.id),
                Usable::Query { .. } => None,
            },
        }
    }

    /// The workspace report `report_id` as a card of `plugin`'s app, when
    /// the member may use it: shared with the workspace, not suspended, and
    /// planning for them.
    async fn usable_workspace_card(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        plugin: &str,
        report_id: Uuid,
    ) -> Result<Option<(ResolvedCard, Report)>, ObjectError> {
        let Some(report) = context.reports.iter().find(|report| {
            report.id == report_id && report.visibility == ReportVisibility::Workspace
        }) else {
            return Ok(None);
        };
        if !self.report_plans(tx, context, report).await? {
            return Ok(None);
        }
        Ok(Some((
            ResolvedCard {
                id: format!("{WORKSPACE_CARD_PREFIX}{}", report.id),
                plugin: plugin.to_owned(),
                label: report.name.clone(),
                description: report.description.clone(),
                presentation: CardPresentation::Report.as_str(),
                route: Some(format!("/reports/{}", report.id)),
                workspace: true,
                personal: false,
                available: true,
                report: Some(report.id),
            },
            report.clone(),
        )))
    }

    /// The reports the workspace added to the app `app_id` of `plugin`, in
    /// order, that the member may use.
    pub(crate) async fn resolve_workspace_cards(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        plugin: &str,
        app_id: &str,
    ) -> Result<Vec<ResolvedCard>, ObjectError> {
        let mut resolved = Vec::new();
        for card in context
            .app_cards
            .iter()
            .filter(|card| card.app_id == app_id)
        {
            if let Some((card, _)) = self
                .usable_workspace_card(tx, context, plugin, card.report_id)
                .await?
            {
                resolved.push(card);
            }
        }
        Ok(resolved)
    }

    /// Runs a report for a card, cut to [`MAX_REPORT_CARD_ROWS`].
    async fn report_body(&self, report: Report) -> Result<CardBody, ObjectError> {
        let (report, result) = match self
            .run_report(report.id, None, Some(MAX_REPORT_CARD_ROWS))
            .await
        {
            Ok(answer) => answer,
            Err(error) => {
                unusable::<()>(error)?;
                return Err(ObjectError::NotFound);
            }
        };
        // The page size bounds a record report; a grouped report returns
        // all its groups, so the answer is cut here too.
        let mut rows = result.rows;
        rows.truncate(usize::from(MAX_REPORT_CARD_ROWS));
        Ok(CardBody::Report {
            report: CardReport {
                id: report.id,
                name: report.name,
                chart: report.chart.as_str(),
                label_column: report.label_column,
                value_column: report.value_column,
            },
            columns: result.columns,
            rows,
        })
    }

    /// Answers a workspace card: the report must be on an app of one of
    /// `plugins`, and usable by the member.
    async fn answer_workspace_card(
        &self,
        plugins: &[&Manifest],
        report_id: &str,
        reports: bool,
    ) -> Result<CardAnswer, ObjectError> {
        let report_id = Uuid::parse_str(report_id).map_err(|_| ObjectError::NotFound)?;
        if !reports {
            return Err(ObjectError::NotFound);
        }
        let mut tx = self.begin().await?;
        let context = self.card_context(tx.as_mut(), reports).await?;
        let mut found = None;
        for card in context
            .app_cards
            .iter()
            .filter(|card| card.report_id == report_id)
        {
            let Some(manifest) = app_plugin(plugins, &card.app_id) else {
                continue;
            };
            let serving = manifest.objects.is_empty() || context.serving.contains(&manifest.id);
            if serving {
                found = Some(manifest.id.clone());
                break;
            }
        }
        let plugin = found.ok_or(ObjectError::NotFound)?;
        let (card, report) = self
            .usable_workspace_card(tx.as_mut(), &context, &plugin, report_id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        tx.commit().await?;
        let body = self.report_body(report).await?;
        Ok(CardAnswer { card, body })
    }

    /// The cards `cards` names, in order, that the member may use: the
    /// rest are left out without a trace. `cards` names cards of `plugins`.
    pub(crate) async fn resolve_cards(
        &self,
        tx: &mut dyn ObjectTx,
        context: &CardContext,
        plugins: &[&Manifest],
        cards: &[CardRef],
        cache: &mut BTreeMap<CardRef, Option<ResolvedCard>>,
    ) -> Result<Vec<ResolvedCard>, ObjectError> {
        let mut resolved = Vec::new();
        for card in cards {
            if let Some(known) = cache.get(card) {
                resolved.extend(known.clone());
                continue;
            }
            let mut found = None;
            if let Some((manifest, decl)) = find(plugins, card) {
                if let Some(usable) = self.usable_card(tx, context, manifest, decl).await? {
                    let route = self
                        .card_route(tx, context, manifest, decl, &usable)
                        .await?;
                    found = Some(self.resolved_card(manifest, decl, route, &usable));
                }
            }
            resolved.extend(found.clone());
            cache.insert(card.clone(), found);
        }
        Ok(resolved)
    }

    /// Answers one card as [`Self::answer_dashboard_card`] does, and with it
    /// what a phone shows of the same records on its own map, when the card
    /// declares one, and the way to a `next` card's record while the member
    /// is on it: only a device's host can show them.
    pub async fn answer_dashboard_card_with_map(
        &self,
        plugins: &[&Manifest],
        card_id: &str,
        reports: bool,
    ) -> Result<CardAnswer, ObjectError> {
        self.answer_card(plugins, card_id, reports, true).await
    }

    /// Answers one card as the member: `card_id` is `<plugin>:<name>` of a
    /// card one of `plugins` declares. `reports` says whether the host
    /// serves reports. A card that does not exist, or that the member may
    /// not use, is [`ObjectError::NotFound`].
    pub async fn answer_dashboard_card(
        &self,
        plugins: &[&Manifest],
        card_id: &str,
        reports: bool,
    ) -> Result<CardAnswer, ObjectError> {
        self.answer_card(plugins, card_id, reports, false).await
    }

    async fn answer_card(
        &self,
        plugins: &[&Manifest],
        card_id: &str,
        reports: bool,
        on_map: bool,
    ) -> Result<CardAnswer, ObjectError> {
        if let Some(id) = card_id.strip_prefix(crate::personal_widgets::PERSONAL_WIDGET_PREFIX) {
            return self.answer_personal_widget(plugins, id).await;
        }
        if let Some(report_id) = card_id.strip_prefix(WORKSPACE_CARD_PREFIX) {
            return self
                .answer_workspace_card(plugins, report_id, reports)
                .await;
        }
        let Some((plugin, name)) = card_id.rsplit_once(':') else {
            return Err(ObjectError::NotFound);
        };
        let card = CardRef {
            plugin: plugin.to_owned(),
            name: name.to_owned(),
        };
        let (manifest, decl) = find(plugins, &card).ok_or(ObjectError::NotFound)?;
        let mut tx = self.begin().await?;
        let context = self.card_context(tx.as_mut(), reports).await?;
        let mut usable = self
            .usable_card(tx.as_mut(), &context, manifest, decl)
            .await?
            .ok_or(ObjectError::NotFound)?;
        if let Usable::Query {
            map, next, object, ..
        } = &mut usable
        {
            if on_map {
                next.journey = journey_plan(manifest, decl, object);
            } else {
                *map = None;
            }
            next.numbers = declared_numbers(plugins, object)
                .unwrap_or_default()
                .to_vec();
        }
        let route = self
            .card_route(tx.as_mut(), &context, manifest, decl, &usable)
            .await?;
        let card = self.resolved_card(manifest, decl, route, &usable);
        self.answer_usable(tx, &context, decl.presentation, card, usable)
            .await
    }

    /// Answers a card that planned for the member, and ends `tx`.
    pub(crate) async fn answer_usable(
        &self,
        mut tx: Box<dyn ObjectTx>,
        context: &CardContext,
        presentation: CardPresentation,
        card: ResolvedCard,
        usable: Usable,
    ) -> Result<CardAnswer, ObjectError> {
        let body = match usable {
            Usable::Report(report) => {
                tx.commit().await?;
                let body = self.report_body(report).await?;
                return Ok(CardAnswer { card, body });
            }
            Usable::Query {
                prepared,
                request,
                page_size,
                object,
                fields,
                address,
                prefer,
                map,
                compare,
                next,
            } => {
                let result = match self
                    .run_prepared(tx.as_mut(), &context.access, &request, page_size, *prepared)
                    .await
                {
                    Ok(result) => result,
                    Err(error) => {
                        unusable::<()>(error)?;
                        return Err(ObjectError::NotFound);
                    }
                };
                let record = |row: &Map<String, Value>, address: Option<&PlaceAddress>| {
                    let id = row
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    CardRecord {
                        route: format!("/o/{object}/{id}"),
                        id,
                        name: row.get("name").cloned().unwrap_or(Value::Null),
                        fields: fields
                            .iter()
                            .map(|(key, label)| CardField {
                                key: key.clone(),
                                label: label.clone(),
                                value: row.get(key).cloned().unwrap_or(Value::Null),
                            })
                            .collect(),
                        address: address
                            .and_then(|address| row.get(&address.own))
                            .filter(|value| !value.is_null())
                            .cloned(),
                        version: None,
                        call: None,
                        through: Vec::new(),
                        map: None,
                    }
                };
                match presentation {
                    CardPresentation::Count => {
                        let compare = match compare {
                            None => None,
                            Some(comparison) => {
                                let Comparison {
                                    label,
                                    prepared,
                                    request,
                                } = *comparison;
                                match self
                                    .run_prepared(
                                        tx.as_mut(),
                                        &context.access,
                                        &request,
                                        1,
                                        prepared,
                                    )
                                    .await
                                {
                                    Ok(result) => Some(CardCompare {
                                        label,
                                        count: first_count(&result.rows),
                                    }),
                                    Err(error) => {
                                        unusable::<()>(error)?;
                                        return Err(ObjectError::NotFound);
                                    }
                                }
                            }
                        };
                        CardBody::Count {
                            count: first_count(&result.rows),
                            compare,
                        }
                    }
                    CardPresentation::Next => {
                        let Some(mut record) =
                            result.rows.first().map(|row| record(row, address.as_ref()))
                        else {
                            tx.commit().await?;
                            let body = CardBody::Next {
                                record: None,
                                actions: Vec::new(),
                                checklist: None,
                                journey: None,
                            };
                            return Ok(CardAnswer { card, body });
                        };
                        tx.commit().await?;
                        let extras = self
                            .next_extras(&object, &mut record, &next, address)
                            .await?;
                        let body = CardBody::Next {
                            record: Some(Box::new(record)),
                            actions: extras.actions,
                            checklist: extras.checklist,
                            journey: extras.journey.map(Box::new),
                        };
                        return Ok(CardAnswer { card, body });
                    }
                    _ => {
                        tx.commit().await?;
                        // Rows often lead to the same few records.
                        let mut reads = Reads::default();
                        let mut records = Vec::new();
                        for row in result.rows.iter().take(usize::from(MAX_CARD_RECORDS)) {
                            let value = |key: &String| row.get(key).cloned().unwrap_or(Value::Null);
                            let mut shown = record(row, map.as_ref().map(|plan| &plan.address));
                            let through = map.as_ref().and_then(|plan| plan.through.as_ref());
                            if let Some(map) = map.as_ref().map(|plan| &plan.map) {
                                shown.map = Some(CardRecordOnMap {
                                    starts: value(&map.starts),
                                    ends: map.ends.as_ref().map(value),
                                    status: value(&map.status),
                                });
                            }
                            let address = map
                                .as_ref()
                                .map(|plan| &plan.address)
                                .filter(|address| address.fallback.is_some())
                                .filter(|_| shown.address.is_none());
                            if through.is_some() || address.is_some() || !prefer.is_empty() {
                                let full = self.readable(&mut reads, &object, &shown.id).await?;
                                if let Some(full) = full {
                                    self.read_along(
                                        &mut reads, &full, &mut shown, through, address, &prefer,
                                    )
                                    .await?;
                                }
                            }
                            records.push(shown);
                        }
                        let body = CardBody::List {
                            records,
                            map: map.map(|plan| plan.map),
                        };
                        return Ok(CardAnswer { card, body });
                    }
                }
            }
        };
        tx.commit().await?;
        Ok(CardAnswer { card, body })
    }

    /// What a `next` card adds to its record `record`, read as the member:
    /// its version; the fields it shows through one of the record's
    /// lookups, from the record that lookup points at, as the member reads
    /// it; the address that stands in for its own when that is empty; who to
    /// call; the actions the card names that are offered on the record and
    /// that the member may run from the card; and its checklist while the
    /// card shows one; and the way to the record, while the member is on
    /// it. A record the member cannot open adds nothing.
    async fn next_extras(
        &self,
        object_name: &str,
        record: &mut CardRecord,
        plan: &NextPlan,
        address: Option<PlaceAddress>,
    ) -> Result<NextExtras, ObjectError> {
        let (full, rights) = match self
            .get_record_with_rights(object_name, &record.id, false)
            .await
        {
            Ok(found) => found,
            Err(ObjectError::NotFound | ObjectError::PermissionDenied) => {
                return Ok(NextExtras::default())
            }
            Err(error) => return Err(error),
        };
        record.version = Some(full.version);
        let mut reads = Reads::default();
        let Some(described) = self.described(&mut reads, object_name).await? else {
            return Ok(NextExtras::default());
        };
        let here = Arc::new(Readable {
            record: full,
            described,
        });
        let address = address
            .as_ref()
            .filter(|address| address.fallback.is_some())
            .filter(|_| record.address.is_none());
        self.read_along(
            &mut reads,
            &here,
            record,
            plan.through.as_ref(),
            address,
            &BTreeMap::new(),
        )
        .await?;
        record.call = self.first_call(&mut reads, &here, &plan.numbers).await?;
        // Where the card, the map and the arrival prompt find it.
        let leads_to = match &plan.journey {
            Some(journey) => self
                .first_address(&mut reads, &here, &journey.address.clone().paths())
                .await?
                .and_then(|(_, address)| address),
            None => None,
        };
        let full = &here.record;
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let object = self.active_object(tx.as_mut(), object_name).await?;
        let wanted = rights.edit && !plan.actions.is_empty();
        let declared = if wanted || plan.journey.is_some() {
            tx.quick_actions(object.id).await?
        } else {
            Vec::new()
        };
        // The plugin's own action of that name: never a workspace one, which
        // an installation keeps under another name.
        let own = |name: &str| {
            declared.iter().find(|action| {
                action.name == name
                    && action.kind == crate::QuickActionKind::Update
                    && action.owner_plugin.as_deref() == Some(plan.plugin.as_str())
            })
        };
        // An action of that name the member may run now, from the card.
        let offered = |name: &str| {
            let action = own(name).filter(|action| {
                rights.edit
                    && crate::quick_actions::offered_on(action, full)
                    && crate::quick_actions::completable(&access, &object, action)
            })?;
            Some(CardAction {
                name: action.name.clone(),
                label: action.label.clone(),
                fields: card_action_fields(&access, &object, action)?,
                confirm: action.confirm,
                message: action.message.is_some(),
            })
        };
        let actions = plan
            .actions
            .iter()
            .filter_map(|name| offered(name))
            .collect();
        let journey = match &plan.journey {
            // The record still holds what the action set, and the member may
            // see where it leads.
            Some(journey) => own(&journey.action)
                .filter(|action| {
                    action
                        .presets
                        .iter()
                        .all(|(key, value)| full.values.get(key) == Some(value))
                })
                .filter(|_| {
                    object
                        .field(&journey.address.own)
                        .is_some_and(|field| field.is_active() && access.field(field).read)
                })
                .map(|action| CardJourney {
                    object: object_name.to_owned(),
                    action: action.name.clone(),
                    address: journey.address.key(),
                    to: leads_to,
                    message: action.message.is_some(),
                    undo: journey.undo.as_deref().and_then(offered),
                }),
            None => None,
        };
        let checklist = match &plan.checklist {
            Some(checklist)
                if checklist
                    .shown_when
                    .as_ref()
                    .is_none_or(|shown| shown.holds(full.values.get(&shown.field))) =>
            {
                self.checklist(tx.as_mut(), &access, checklist, &record.id)
                    .await?
            }
            _ => None,
        };
        tx.commit().await?;
        Ok(NextExtras {
            actions,
            checklist,
            journey,
        })
    }

    /// Adds to `shown` what its card reads along the references of its
    /// record `full`, as the member: the fields through a lookup, where it
    /// is by `address`, and the texts preferred to its own fields. What
    /// they may not read is left out.
    async fn read_along(
        &self,
        reads: &mut Reads,
        full: &Arc<Readable>,
        shown: &mut CardRecord,
        through: Option<&ThroughPlan>,
        address: Option<&PlaceAddress>,
        prefer: &BTreeMap<String, Vec<String>>,
    ) -> Result<(), ObjectError> {
        if let Some(through) = through {
            shown.through = self.through_fields(reads, full, through).await?;
        }
        if let Some(address) = address {
            let found = self
                .first_address(reads, full, &address.clone().paths())
                .await?;
            shown.address = found.and_then(|(_, address)| address);
        }
        for field in &mut shown.fields {
            let Some(paths) = prefer.get(&field.key) else {
                continue;
            };
            if let Some(text) = self.first_path_text(reads, full, paths, plain_text).await? {
                field.value = Value::String(cut(&text));
            }
        }
        Ok(())
    }

    /// The fields a card shows of the record its record's lookup points at,
    /// as the member reads it: a field they may not read is left out, with
    /// whatever is preferred to it, and a record they may not open, or no
    /// record, gives none.
    async fn through_fields(
        &self,
        reads: &mut Reads,
        record: &Arc<Readable>,
        plan: &ThroughPlan,
    ) -> Result<Vec<CardThroughField>, ObjectError> {
        let lookup = &plan.lookup;
        let mut shown = Vec::new();
        let Some(target) = self.follow(reads, record, lookup).await? else {
            return Ok(shown);
        };
        for key in &plan.fields {
            // Plain text only, cut to what a card shows: the manifest
            // names text fields, and a field changed since is left out.
            let Some((label, field_type)) = target
                .field(key)
                .filter(|field| plain_text(field))
                .map(|field| (field.label.clone(), field.field_type.as_str()))
            else {
                continue;
            };
            let paths: Vec<String> = plan
                .prefer
                .get(key)
                .into_iter()
                .flatten()
                .chain([key])
                .map(|path| format!("{lookup}.{path}"))
                .collect();
            let Some(text) = self
                .first_path_text(reads, record, &paths, plain_text)
                .await?
            else {
                continue;
            };
            shown.push(CardThroughField {
                key: key.clone(),
                label,
                field_type,
                value: Value::String(cut(&text)),
            });
        }
        Ok(shown)
    }

    /// A `next` card's checklist for the record `public_id`, as the member
    /// reads it; none when they cannot read its object or fields.
    async fn checklist(
        &self,
        tx: &mut dyn ObjectTx,
        access: &ObjectAccess,
        plan: &ChecklistPlan,
        public_id: &str,
    ) -> Result<Option<CardChecklist>, ObjectError> {
        let Some(object) = tx
            .object_by_api_name(&plan.object)
            .await?
            .filter(|object| object.is_active() && access.for_object(object.id).read)
        else {
            return Ok(None);
        };
        let mut select = vec!["id", "name", "version", plan.done.as_str()];
        if let Some(required) = &plan.required {
            select.push(required);
        }
        let order = match &plan.order {
            Some(order) => format!("{order}, created_at"),
            None => "created_at".to_owned(),
        };
        let request = QueryRequest {
            q: format!(
                "SELECT {} FROM {} WHERE {} = {} ORDER BY {order}",
                select.join(", "),
                plan.object,
                plan.field,
                crate::related::literal(public_id),
            ),
            page_size: Some(plugin_contract::cards::MAX_CHECKLIST_ITEMS),
            ..QueryRequest::default()
        };
        let result = match self.query_in(tx, access, &request).await {
            Ok(result) => result,
            Err(error) => return unusable(error),
        };
        let done_edit = object
            .field(&plan.done)
            .is_some_and(|field| access.field(field).edit);
        let mut items = Vec::new();
        for row in &result.rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            let editable = done_edit
                && match tx.record(object.id, id).await? {
                    Some(item) => self.rights_on(tx, access, &object, &item).await?.edit,
                    None => false,
                };
            let flag = |key: Option<&String>| {
                key.and_then(|key| row.get(key))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            };
            items.push(CardChecklistItem {
                id: id.to_owned(),
                name: row.get("name").cloned().unwrap_or(Value::Null),
                done: flag(Some(&plan.done)),
                required: flag(plan.required.as_ref()),
                version: row.get("version").and_then(Value::as_i64).unwrap_or(0),
                editable,
            });
        }
        Ok(Some(CardChecklist {
            object: plan.object.clone(),
            done: plan.done.clone(),
            items,
        }))
    }
}
