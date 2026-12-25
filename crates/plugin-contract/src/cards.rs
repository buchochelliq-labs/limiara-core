//! Dashboard cards a plugin declares (ADR 0041 §5).
//!
//! `[[dashboard_cards]]` in `plugin.toml` describes the cards an app's
//! Today home is built from. A card is inert data: a name, a label, a
//! presentation the host draws with its own components, and either a
//! record query (ADR 0019) or one of the plugin's saved reports. The
//! kernel answers a card as the member who looks at it, through the object
//! engine, so a card never grants anything: a card whose objects, fields
//! or report the member cannot read is not shown at all.
//!
//! Presentations:
//!
//! - `list`: up to ten records of a record query, each with its name and
//!   up to three of the fields the query selects (`fields`); optionally
//!   with what a device needs to show the same records on a map (`map`),
//!   and then with fields through one of their lookups (`through`);
//! - `count`: the number of records a `SELECT COUNT() … FROM …` query
//!   counts, without `GROUP BY`, optionally beside a comparison period
//!   (`compare`): a second count over the same object, under the same
//!   rules, with a short label such as "yesterday";
//! - `next`: the first record of a record query, with up to three fields,
//!   its address and, for "what to do now", up to three of its object's
//!   update quick actions the card names (`actions`), each shown while it
//!   is offered on the record; optionally with up to three fields of the
//!   record one of its lookups points at (`through`), a number to call
//!   (`call`), and a checklist
//!   (`checklist`): the records of another of the plugin's objects that
//!   point at it, ticked through one of their boolean fields;
//! - `report`: one of the plugin's `[[reports]]`.
//!
//! The query's `FROM` names one of the plugin's own objects or a
//! dependency's (or optional dependency's), as app items do. What the
//! contract can check from the text, it checks here: the query's shape for
//! its presentation, its `FROM` object, that each of `fields` is selected
//! as written, and the plugin's own objects, fields and reports. Whether
//! the query plans against the workspace's objects is checked by the
//! engine, for each member, every time the card is offered or answered.

use crate::apps::{check_item, AppItemDecl, AppScope, AppViewDecl};
use crate::objects::{valid_object_name, ObjectFieldType, OfferedWhenDecl};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Cards per plugin.
pub const MAX_PLUGIN_CARDS: usize = 12;
/// Characters in a card's label.
pub const MAX_CARD_LABEL: usize = 80;
/// Characters in a card's description.
pub const MAX_CARD_DESCRIPTION: usize = 200;
/// Characters in a card's query, as in a report's.
pub const MAX_CARD_QUERY: usize = 10_000;
/// Fields a `list` or `next` card shows beside the record's name.
pub const MAX_CARD_FIELDS: usize = 3;
/// Records a `list` card shows, whatever its query asks for.
pub const MAX_CARD_RECORDS: u16 = 10;
/// Characters in a count card's comparison label.
pub const MAX_COMPARE_LABEL: usize = 40;
/// Quick actions a `next` card offers.
pub const MAX_CARD_ACTIONS: usize = 3;
/// Fields a `next` card shows through one of its record's lookups.
pub const MAX_THROUGH_FIELDS: usize = 3;
/// Paths a card tries for one value, in order.
pub const MAX_CARD_PATHS: usize = 4;
/// References a card's path may follow.
pub const MAX_CARD_PATH_REFERENCES: usize = 2;
/// Items a `next` card's checklist shows.
pub const MAX_CHECKLIST_ITEMS: u16 = 50;

/// Standard fields (ADR 0014) a card may show beside the record's name.
/// `id` and `name` are always part of a card's record.
pub const CARD_STANDARD_FIELDS: [&str; 6] = [
    "owner",
    "created_at",
    "created_by",
    "updated_at",
    "updated_by",
    "touched_at",
];

/// A dashboard card a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DashboardCardDecl {
    /// Unique per plugin: `[a-z][a-z0-9_]*`. The card's id is
    /// `<plugin id>:<name>`; it is never shown.
    pub name: String,
    /// The card's heading.
    pub label: String,
    /// One line saying what the card shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub presentation: CardPresentation,
    /// A record query (ADR 0019) for `list`, `count` and `next`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// For `list` and `next`: up to three fields the query selects, as
    /// written in its `SELECT` (API names of the `FROM` object's fields,
    /// without an alias or a relationship path), shown beside the name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// For `report`: the name of one of the plugin's `[[reports]]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    /// Where the card's heading links. By default, the list of the query's
    /// `FROM` object, or the card's report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<CardTargetDecl>,
    /// For `count` only: a comparison period shown under the number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<CardCompareDecl>,
    /// For `next` only: the record's checklist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checklist: Option<CardChecklistDecl>,
    /// For `next` only: up to three of the `FROM` object's update quick
    /// actions, by name, in the order the card offers them. A card offers
    /// no other action, so actions a workspace adds never crowd these out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    /// For `next`, and for a `list` with a `map`: fields of the record one
    /// of the record's lookups points at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub through: Option<CardThroughDecl>,
    /// For `list` only: what shows its records on a map as well.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<CardMapDecl>,
    /// For `list` only: for one of its text `fields`, up to four paths from
    /// the record read before it, the first with a text shown in its place
    /// ([`CardThroughDecl::prefer`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prefer: BTreeMap<String, Vec<String>>,
    /// For `next`, and for a `list` with a `map`: `<lookup>.<address
    /// field>`, the address shown for a record whose own is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_fallback: Option<String>,
    /// For `next` only: phone fields tried in order, each a path from the
    /// record. The first that holds a number the member may read is the
    /// one the card's Call button dials; with none there is no button.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub call: Vec<String>,
}

/// How a `list` card's records are shown on a map, on a device that has
/// one: where each is, when it is and how far along it is, by short names
/// of the card object's own fields. The engine reads them as the member; a
/// member who may not read the address, the start or the status is offered
/// the card without its map.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardMapDecl {
    /// An address field: its coordinates, as they were saved, place the
    /// record. Nothing is looked up from its text.
    pub address: String,
    /// A date and time field.
    pub starts: String,
    /// A date and time field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<String>,
    /// A single-value picklist, whose options' outcomes say which records
    /// are finished.
    pub status: String,
}

/// Up to three `fields` of the record the card's record points at through
/// its lookup `lookup`, both by short name. The engine reads that record as
/// the member, so a field they may not read is left out, and a record they
/// may not open shows nothing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardThroughDecl {
    pub lookup: String,
    pub fields: Vec<String>,
    /// For one of `fields`, up to four paths from the looked-up record read
    /// before it, the first with a text shown in its place: a linked
    /// customer's name before one typed on the job. A path is
    /// `<field>` or `<reference>.<field>`, by short names, through a lookup
    /// or a related-to field; `name` is the record name. With the card's
    /// own lookup it follows at most [`MAX_CARD_PATH_REFERENCES`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prefer: BTreeMap<String, Vec<String>>,
}

/// A `next` card's checklist: the records of `object`, one of the plugin's
/// own objects, whose lookup `field` points at the card's record, ordered
/// by `order` and ticked through the boolean `done`. Fields are named by
/// short name. The engine reads the items as the member, so they see only
/// those they may read, and may tick only those they may edit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardChecklistDecl {
    pub object: String,
    /// Its lookup to the card's `FROM` object.
    pub field: String,
    /// Its boolean field an item is ticked through.
    pub done: String,
    /// Its boolean field that marks an item as required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<String>,
    /// Its number field the items are ordered by, then by when they were
    /// made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    /// Shown only while one of the card object's single-value picklists
    /// holds one of some values, such as a record in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown_when: Option<OfferedWhenDecl>,
}

/// A count card's comparison period: a second `SELECT COUNT() … FROM …`
/// over the card's own `FROM` object, usually the same conditions over an
/// earlier date literal (`YESTERDAY`, `LAST_WEEK`, …), and a short label
/// the host shows beside its count ("2 yesterday"). The label is declared,
/// never computed, and shown as written, like the card's own label.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardCompareDecl {
    /// The comparison count: `SELECT COUNT() … FROM <same object>`, without
    /// `GROUP BY`.
    pub query: String,
    /// What the comparison count is, in a few words: "yesterday", "last
    /// week".
    pub label: String,
}

/// How a card shows its answer: a host component, never plugin markup.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum CardPresentation {
    List,
    Count,
    Next,
    Report,
}

impl CardPresentation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Count => "count",
            Self::Next => "next",
            Self::Report => "report",
        }
    }
}

/// Where a card's heading links: an object (optionally in a view), or a
/// report, named as app items name them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CardTargetDecl {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<AppViewDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

impl CardTargetDecl {
    /// The target as an app item, which names things the same way.
    pub fn as_item(&self) -> AppItemDecl {
        AppItemDecl {
            object: self.object.clone(),
            view: self.view,
            report: self.report.clone(),
            page: None,
        }
    }
}

/// Why a card declaration was refused, naming the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardDeclIssue {
    pub card: String,
    pub reason: &'static str,
}

/// The parts of a query's text a card's rules look at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryOutline {
    /// The `SELECT` items as written, trimmed.
    pub select: Vec<String>,
    /// The `FROM` object's API name.
    pub from: String,
    /// Whether the query has a `GROUP BY`.
    pub grouped: bool,
}

/// The query's text with quoted text blanked out, byte for byte, so
/// keywords are found only outside literals.
fn masked(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut quoted = false;
    let mut escaped = false;
    for character in query.chars() {
        if quoted {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '\'' {
                quoted = false;
                out.push('\'');
                continue;
            }
            out.extend(std::iter::repeat_n('x', character.len_utf8()));
        } else {
            if character == '\'' {
                quoted = true;
            }
            out.push(character);
        }
    }
    out
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':' | b'.' | b'$')
}

/// Where `keyword` (uppercase) starts as a whole word in `upper`, from
/// `from`.
fn keyword_at(upper: &str, keyword: &str, from: usize) -> Option<usize> {
    let bytes = upper.as_bytes();
    let mut start = from;
    while let Some(found) = upper.get(start..)?.find(keyword) {
        let at = start + found;
        let end = at + keyword.len();
        let before = at == 0 || !word_byte(bytes[at - 1]);
        let after = end >= bytes.len() || !word_byte(bytes[end]);
        if before && after {
            return Some(at);
        }
        start = at + 1;
    }
    None
}

/// The outline of a query's text: `None` when it does not start with
/// `SELECT … FROM <object>`.
pub fn query_outline(query: &str) -> Option<QueryOutline> {
    let masked = masked(query);
    let upper = masked.to_ascii_uppercase();
    let trimmed = upper.trim_start();
    let start = upper.len() - trimmed.len();
    if keyword_at(&upper, "SELECT", start) != Some(start) {
        return None;
    }
    let from = keyword_at(&upper, "FROM", start)?;
    let mut select = Vec::new();
    let mut depth = 0_i32;
    let mut item = String::new();
    // Masking keeps every character's byte length, so the masked text and
    // the query share byte offsets: walk the query's characters and read
    // the masked byte at each one, where quoted text is only `x`.
    let begin = start + "SELECT".len();
    let masked_bytes = masked.as_bytes();
    for (index, original) in query.get(begin..from)?.char_indices() {
        match masked_bytes.get(begin + index) {
            Some(b'(') => depth += 1,
            Some(b')') => depth -= 1,
            Some(b',') if depth == 0 => {
                select.push(item.trim().to_owned());
                item.clear();
                continue;
            }
            _ => {}
        }
        item.push(original);
    }
    select.push(item.trim().to_owned());
    if select.iter().any(String::is_empty) {
        return None;
    }
    let object: String = query[from + "FROM".len()..]
        .trim_start()
        .chars()
        .take_while(|character| !character.is_whitespace())
        .collect();
    if object.is_empty() {
        return None;
    }
    let grouped = keyword_at(&upper, "GROUP", from)
        .is_some_and(|at| upper[at + "GROUP".len()..].trim_start().starts_with("BY"));
    Some(QueryOutline {
        select,
        from: object,
        grouped,
    })
}

/// Whether a select item is `COUNT()`, optionally aliased.
pub fn is_count_item(item: &str) -> bool {
    let upper = item.to_ascii_uppercase();
    let Some(rest) = upper.strip_prefix("COUNT") else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix('(') else {
        return false;
    };
    let Some(alias) = rest.trim_start().strip_prefix(')') else {
        return false;
    };
    let alias = alias.trim();
    alias.is_empty()
        || (alias
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            && alias
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'))
}

/// Checks a plugin's card declarations. `scope` says what a query, a
/// target or a report may name, as for app items.
pub fn validate_cards(
    cards: &[DashboardCardDecl],
    scope: &AppScope<'_>,
) -> Result<(), CardDeclIssue> {
    if cards.len() > MAX_PLUGIN_CARDS {
        return Err(CardDeclIssue {
            card: String::new(),
            reason: "a plugin may declare at most 12 dashboard cards",
        });
    }
    let mut names = std::collections::BTreeSet::new();
    for card in cards {
        let issue = |reason| CardDeclIssue {
            card: card.name.clone(),
            reason,
        };
        if !valid_object_name(&card.name) {
            return Err(issue(
                "a card's name must be a lowercase letter followed by lowercase letters, digits or single underscores, up to 63",
            ));
        }
        if !names.insert(card.name.as_str()) {
            return Err(issue("duplicate card name"));
        }
        let label = card.label.trim();
        if label.is_empty() || label.chars().count() > MAX_CARD_LABEL {
            return Err(issue("a card's label must have 1 to 80 characters"));
        }
        if card.description.as_deref().is_some_and(|text| {
            text.trim().is_empty() || text.chars().count() > MAX_CARD_DESCRIPTION
        }) {
            return Err(issue("a card's description must have 1 to 200 characters"));
        }
        if let Some(target) = &card.target {
            let Some(item) = target.as_item().resolve(scope.plugin_id) else {
                return Err(issue(
                    "a card's target names exactly one of object or report, and a view only with an object",
                ));
            };
            check_item(&item, scope).map_err(|_| {
                issue("a card's target names one of the plugin's objects or reports, or a dependency's")
            })?;
        }
        if card.map.is_some() && card.presentation != CardPresentation::List {
            return Err(issue("only a list card has a map"));
        }
        if card.presentation != CardPresentation::Next && !card.call.is_empty() {
            return Err(issue("only a next card has a number to call"));
        }
        if card.presentation != CardPresentation::List && !card.prefer.is_empty() {
            return Err(issue("only a list card prefers other fields to its own"));
        }
        if card.address_fallback.is_some()
            && card.presentation != CardPresentation::Next
            && card.map.is_none()
        {
            return Err(issue(
                "only a next card, or a list card with a map, has an address to fall back to",
            ));
        }
        match card.presentation {
            CardPresentation::Report => {
                if card.compare.is_some() {
                    return Err(issue("only a count card has a comparison"));
                }
                if card.query.is_some() || !card.fields.is_empty() {
                    return Err(issue(
                        "a report card names a report, and no query or fields",
                    ));
                }
                let Some(report) = card.report.as_deref() else {
                    return Err(issue("a report card names one of the plugin's reports"));
                };
                if !scope.reports.iter().any(|declared| declared.name == report) {
                    return Err(issue("a report card names one of the plugin's reports"));
                }
            }
            presentation => {
                if card.report.is_some() {
                    return Err(issue("only a report card names a report"));
                }
                let Some(query) = card.query.as_deref().map(str::trim) else {
                    return Err(issue("a list, count or next card has a query"));
                };
                if query.is_empty() || query.chars().count() > MAX_CARD_QUERY {
                    return Err(issue("a card's query must have 1 to 10000 characters"));
                }
                let Some(outline) = query_outline(query) else {
                    return Err(issue("a card's query must start SELECT … FROM <object>"));
                };
                check_from(&outline.from, scope).map_err(issue)?;
                if presentation == CardPresentation::Count {
                    if !card.fields.is_empty() {
                        return Err(issue("a count card shows no fields"));
                    }
                    if !counts_only(&outline) {
                        return Err(issue(
                            "a count card's query selects only COUNT(), without GROUP BY",
                        ));
                    }
                    if let Some(compare) = &card.compare {
                        check_compare(compare, &outline).map_err(issue)?;
                    }
                    if card.checklist.is_some() {
                        return Err(issue("only a next card has a checklist"));
                    }
                } else {
                    if card.compare.is_some() {
                        return Err(issue("only a count card has a comparison"));
                    }
                    match (&card.checklist, presentation) {
                        (None, _) => {}
                        (Some(checklist), CardPresentation::Next) => {
                            check_checklist(checklist, &outline, scope).map_err(issue)?;
                        }
                        (Some(_), _) => return Err(issue("only a next card has a checklist")),
                    }
                    if presentation == CardPresentation::Next {
                        check_card_actions(&card.actions, &outline, scope).map_err(issue)?;
                    } else if !card.actions.is_empty() {
                        return Err(issue("only a next card has actions"));
                    }
                    if let Some(map) = &card.map {
                        check_map(map, &outline, scope).map_err(issue)?;
                    }
                    if let Some(through) = &card.through {
                        if presentation == CardPresentation::List && card.map.is_none() {
                            return Err(issue(
                                "only a next card, or a list card with a map, has through fields",
                            ));
                        }
                        check_through(through, &outline, scope).map_err(issue)?;
                    }
                    if outline.grouped || outline.select.iter().any(|item| item.contains('(')) {
                        return Err(issue(
                            "a list or next card's query selects records, not aggregates",
                        ));
                    }
                    check_fields(card, &outline, scope).map_err(issue)?;
                    check_paths(card, &outline, scope).map_err(issue)?;
                }
            }
        }
    }
    Ok(())
}

/// A `next` card's checklist: of the plugin's own objects, pointing at the
/// card's own `FROM` object, which is the plugin's too.
fn check_checklist(
    checklist: &CardChecklistDecl,
    card: &QueryOutline,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    let own = |api_name: &str| {
        api_name
            .split_once(':')
            .filter(|(plugin, _)| *plugin == scope.plugin_id)
            .and_then(|(_, name)| scope.objects.iter().find(|object| object.name == name))
    };
    let Some(record_object) = own(&card.from) else {
        return Err("a checklist's card reads one of the plugin's own objects");
    };
    let Some(object) = scope
        .objects
        .iter()
        .find(|object| object.name == checklist.object)
    else {
        return Err("a checklist's object is one of the plugin's own objects");
    };
    let field = |name: &str| object.fields.iter().find(|field| field.name == name);
    let points_here = field(&checklist.field).is_some_and(|field| {
        field.field_type == ObjectFieldType::Lookup
            && field.reference_object.as_deref() == Some(card.from.as_str())
    });
    if !points_here {
        return Err("a checklist's field is a lookup on its object to the card's object");
    }
    let boolean =
        |name: &str| field(name).is_some_and(|field| field.field_type == ObjectFieldType::Boolean);
    if !boolean(&checklist.done) {
        return Err("a checklist's done field is one of its object's boolean fields");
    }
    if checklist
        .required
        .as_deref()
        .is_some_and(|name| !boolean(name))
    {
        return Err("a checklist's required field is one of its object's boolean fields");
    }
    if checklist.order.as_deref().is_some_and(|name| {
        !field(name).is_some_and(|field| field.field_type == ObjectFieldType::Number)
    }) {
        return Err("a checklist's order field is one of its object's number fields");
    }
    if let Some(shown_when) = &checklist.shown_when {
        let picklist = record_object.fields.iter().find(|field| {
            field.name == shown_when.field && field.field_type == ObjectFieldType::Picklist
        });
        let Some(picklist) = picklist else {
            return Err("a checklist's shown_when names one of the card object's picklists");
        };
        let known = shown_when
            .values
            .iter()
            .all(|value| picklist.options.iter().any(|option| &option.value == value));
        if shown_when.values.is_empty() || shown_when.values.len() > 50 || !known {
            return Err("a checklist's shown_when names 1 to 50 of the picklist's values");
        }
    }
    Ok(())
}

/// The plugin's own object a card's query reads, if it is one.
fn own_object<'a>(card: &QueryOutline, scope: &AppScope<'a>) -> Option<&'a crate::ObjectDecl> {
    card.from
        .split_once(':')
        .filter(|(plugin, _)| *plugin == scope.plugin_id)
        .and_then(|(_, name)| scope.objects.iter().find(|object| object.name == name))
}

/// A `next` card's actions: at most three, each once, each an update quick
/// action the card's own `FROM` object declares.
fn check_card_actions(
    actions: &[String],
    card: &QueryOutline,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    if actions.is_empty() {
        return Ok(());
    }
    if actions.len() > MAX_CARD_ACTIONS {
        return Err("a next card offers at most 3 actions");
    }
    let Some(object) = own_object(card, scope) else {
        return Err("a card with actions reads one of the plugin's own objects");
    };
    for (index, name) in actions.iter().enumerate() {
        if actions[..index].contains(name) {
            return Err("a next card names each action once");
        }
        if !object
            .quick_actions
            .iter()
            .any(|action| &action.name == name)
        {
            return Err("a next card's actions are quick actions its object declares");
        }
    }
    Ok(())
}

/// A `list` card's map: fields of the plugin's own object, each of the
/// type its place on the map needs.
fn check_map(
    map: &CardMapDecl,
    card: &QueryOutline,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    let Some(object) = own_object(card, scope) else {
        return Err("a card with a map reads one of the plugin's own objects");
    };
    let is = |name: &str, field_type: ObjectFieldType| {
        object
            .fields
            .iter()
            .any(|field| field.name == name && field.field_type == field_type)
    };
    if !is(&map.address, ObjectFieldType::Address) {
        return Err("a map's address is one of its object's address fields");
    }
    if !is(&map.starts, ObjectFieldType::DateTime)
        || map
            .ends
            .as_deref()
            .is_some_and(|ends| !is(ends, ObjectFieldType::DateTime))
    {
        return Err("a map's starts and ends are date and time fields of its object");
    }
    if !is(&map.status, ObjectFieldType::Picklist) {
        return Err("a map's status is one of its object's single-value picklists");
    }
    Ok(())
}

/// A card's through fields: a lookup of the card's own object to
/// another of the plugin's objects, and up to three of that object's fields.
fn check_through(
    through: &CardThroughDecl,
    card: &QueryOutline,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    let Some(object) = own_object(card, scope) else {
        return Err("a card with through fields reads one of the plugin's own objects");
    };
    let target = looked_up(object, &through.lookup, scope);
    let Some(target) = target else {
        return Err(
            "a card's through lookup is a lookup of its object to one of the plugin's objects",
        );
    };
    if through.fields.is_empty() || through.fields.len() > MAX_THROUGH_FIELDS {
        return Err("a card shows 1 to 3 fields through its lookup");
    }
    for (index, name) in through.fields.iter().enumerate() {
        let Some(field) = target.fields.iter().find(|field| &field.name == name) else {
            return Err("a card's through fields are fields of the looked-up object, each once");
        };
        if through.fields[..index].contains(name) {
            return Err("a card's through fields are fields of the looked-up object, each once");
        }
        // Shown as written, without the field's definition: a lookup's id
        // or a picklist's stored value would read wrong.
        if !plain_text(field.field_type) {
            return Err("a card's through fields are plain text: text, long text, email or phone");
        }
    }
    if !through
        .prefer
        .keys()
        .all(|key| through.fields.contains(key))
    {
        return Err("a card prefers other fields only to one of its through fields");
    }
    check_preferred(&through.prefer, object, Some(&through.lookup), scope)
}

/// The plugin's own object that the lookup `name` of `object` points at.
fn looked_up<'a>(
    object: &crate::ObjectDecl,
    name: &str,
    scope: &AppScope<'a>,
) -> Option<&'a crate::ObjectDecl> {
    object
        .fields
        .iter()
        .find(|field| field.name == name && field.field_type == ObjectFieldType::Lookup)
        .and_then(|field| field.reference_object.as_deref())
        .and_then(|reference| reference.split_once(':'))
        .filter(|(plugin, _)| *plugin == scope.plugin_id)
        .and_then(|(_, name)| scope.objects.iter().find(|object| object.name == name))
}

/// Whether a path of short names from `object` leads to something a card
/// may read as `allowed` says. What the manifest declares is checked here;
/// past a reference to another plugin's objects, only the path's shape and
/// length can be, and the engine reads nothing where there is no field.
fn path_leads(
    object: &crate::ObjectDecl,
    path: &str,
    scope: &AppScope<'_>,
    name_allowed: bool,
    allowed: fn(ObjectFieldType) -> bool,
) -> bool {
    let segments: Vec<&str> = path.split('.').collect();
    if segments.len() > MAX_CARD_PATH_REFERENCES + 1
        || !segments.iter().all(|segment| valid_object_name(segment))
    {
        return false;
    }
    let mut object = object;
    for (index, segment) in segments.iter().enumerate() {
        let field = object.fields.iter().find(|field| field.name == *segment);
        if index + 1 == segments.len() {
            return (name_allowed && *segment == "name")
                || field.is_some_and(|field| allowed(field.field_type));
        }
        match field.map(|field| field.field_type) {
            Some(ObjectFieldType::RelatedTo) => return true,
            Some(ObjectFieldType::Lookup) => match looked_up(object, segment, scope) {
                Some(target) => object = target,
                None => return true,
            },
            _ => return false,
        }
    }
    false
}

/// Whether a field is the plain text a card shows as written.
fn plain_text(field_type: ObjectFieldType) -> bool {
    matches!(
        field_type,
        ObjectFieldType::Text
            | ObjectFieldType::LongText
            | ObjectFieldType::Email
            | ObjectFieldType::Phone
    )
}

/// The paths a card reads before some of its text fields: from `object`,
/// its own, or from the record `lookup` of it points at.
fn check_preferred(
    prefer: &BTreeMap<String, Vec<String>>,
    object: &crate::ObjectDecl,
    lookup: Option<&str>,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    for paths in prefer.values() {
        if paths.is_empty() || paths.len() > MAX_CARD_PATHS {
            return Err("a card prefers 1 to 4 field paths to one of its fields");
        }
        let leads = |path: &String| match lookup {
            Some(lookup) => {
                let path = format!("{lookup}.{path}");
                path_leads(object, &path, scope, true, plain_text)
            }
            None => path_leads(object, path, scope, true, plain_text),
        };
        if !paths.iter().all(leads) {
            return Err(
                "a card prefers text fields: <field> or a path through at most two references",
            );
        }
    }
    Ok(())
}

/// A card's paths from its own record: those preferred to its fields, the
/// address it falls back to and the numbers it may call.
fn check_paths(
    card: &DashboardCardDecl,
    outline: &QueryOutline,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    if card.prefer.is_empty() && card.address_fallback.is_none() && card.call.is_empty() {
        return Ok(());
    }
    let Some(object) = own_object(outline, scope) else {
        return Err("a card with field paths reads one of the plugin's own objects");
    };
    for key in card.prefer.keys() {
        let text = key
            .split_once(':')
            .and_then(|(_, name)| object.fields.iter().find(|field| field.name == name))
            .is_some_and(|field| plain_text(field.field_type));
        if !text || !card.fields.contains(key) {
            return Err("a card prefers other fields only to a text field it shows");
        }
    }
    check_preferred(&card.prefer, object, None, scope)?;
    if let Some(path) = &card.address_fallback {
        let address = path.split_once('.').is_some_and(|(lookup, name)| {
            looked_up(object, lookup, scope).is_some_and(|target| {
                target
                    .fields
                    .iter()
                    .any(|field| field.name == name && field.field_type == ObjectFieldType::Address)
            })
        });
        if !address {
            return Err(
                "a card's address falls back to <lookup>.<address field> of one of the plugin's objects",
            );
        }
    }
    if card.call.len() > MAX_CARD_PATHS
        || !card.call.iter().all(|path| {
            path_leads(object, path, scope, false, |field_type| {
                field_type == ObjectFieldType::Phone
            })
        })
    {
        return Err(
            "a card calls 1 to 4 phone fields: <field> or a path through at most two references",
        );
    }
    Ok(())
}

/// Whether an outline selects only `COUNT()`, without `GROUP BY`.
fn counts_only(outline: &QueryOutline) -> bool {
    outline.select.len() == 1 && is_count_item(&outline.select[0]) && !outline.grouped
}

/// A count card's comparison: a short label and a count over the card's
/// own `FROM` object, under the card's own rules.
fn check_compare(compare: &CardCompareDecl, card: &QueryOutline) -> Result<(), &'static str> {
    let label = compare.label.trim();
    if label.is_empty()
        || label.chars().count() > MAX_COMPARE_LABEL
        || label.chars().any(char::is_control)
    {
        return Err("a comparison's label must have 1 to 40 characters");
    }
    let query = compare.query.trim();
    if query.is_empty() || query.chars().count() > MAX_CARD_QUERY {
        return Err("a comparison's query must have 1 to 10000 characters");
    }
    let Some(outline) = query_outline(query) else {
        return Err("a comparison's query must start SELECT … FROM <object>");
    };
    if outline.from != card.from {
        return Err("a comparison's query reads the card's own object");
    }
    if !counts_only(&outline) {
        return Err("a comparison's query selects only COUNT(), without GROUP BY");
    }
    Ok(())
}

fn check_from(from: &str, scope: &AppScope<'_>) -> Result<(), &'static str> {
    let Some((plugin, name)) = from.split_once(':') else {
        return Err("a card's query reads one of the plugin's objects, or a dependency's");
    };
    if plugin == scope.plugin_id {
        if scope.objects.iter().any(|object| object.name == name) {
            Ok(())
        } else {
            Err("a card's query reads an object the plugin does not declare")
        }
    } else if scope.dependencies.contains(&plugin) && valid_object_name(name) {
        Ok(())
    } else {
        Err("a card's query reads one of the plugin's objects, or a dependency's")
    }
}

fn check_fields(
    card: &DashboardCardDecl,
    outline: &QueryOutline,
    scope: &AppScope<'_>,
) -> Result<(), &'static str> {
    if card.fields.len() > MAX_CARD_FIELDS {
        return Err("a card shows at most 3 fields");
    }
    let mut seen = std::collections::BTreeSet::new();
    for field in &card.fields {
        if !seen.insert(field.as_str()) {
            return Err("duplicate card field");
        }
        if !outline.select.iter().any(|item| item == field) {
            return Err(
                "a card's fields are fields of its object that its query selects, as written",
            );
        }
        if CARD_STANDARD_FIELDS.contains(&field.as_str()) {
            continue;
        }
        // A field of the object itself: no relationship path.
        let Some((namespace, name)) = field
            .split_once(':')
            .filter(|(_, name)| valid_object_name(name))
        else {
            return Err(
                "a card's fields are fields of its object that its query selects, as written",
            );
        };
        // The plugin's own object: the field must be one it declares.
        if let Some(object) = outline
            .from
            .strip_prefix(scope.plugin_id)
            .and_then(|rest| rest.strip_prefix(':'))
            .and_then(|object| {
                scope
                    .objects
                    .iter()
                    .find(|declared| declared.name == object)
            })
        {
            if namespace != scope.plugin_id || !object.fields.iter().any(|f| f.name == name) {
                return Err("a card's field is not a field its object declares");
            }
        }
    }
    Ok(())
}

/// A card an app's home shows, qualified by its plugin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CardRef {
    pub plugin: String,
    pub name: String,
}

impl CardRef {
    /// `name` for the plugin's own card, `<dependency id>:<name>` for a
    /// dependency's.
    pub fn resolve(text: &str, plugin_id: &str) -> Self {
        match text.split_once(':') {
            Some((plugin, name)) => Self {
                plugin: plugin.to_owned(),
                name: name.to_owned(),
            },
            None => Self {
                plugin: plugin_id.to_owned(),
                name: text.to_owned(),
            },
        }
    }

    /// The card's id: `<plugin id>:<name>`.
    pub fn id(&self) -> String {
        format!("{}:{}", self.plugin, self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_find_keywords_outside_text() {
        let outline = query_outline(
            "select name, p.x:status FROM p.x:visit WHERE name = 'from group by' ORDER BY name",
        )
        .expect("outline");
        assert_eq!(outline.select, ["name", "p.x:status"]);
        assert_eq!(outline.from, "p.x:visit");
        assert!(!outline.grouped);
        let grouped =
            query_outline("SELECT p.x:status, COUNT() n FROM p.x:visit GROUP  BY p.x:status")
                .expect("outline");
        assert!(grouped.grouped);
        assert_eq!(grouped.select, ["p.x:status", "COUNT() n"]);
        assert!(query_outline("name FROM p.x:visit").is_none());
        assert!(query_outline("SELECT FROM p.x:visit").is_none());
        assert!(query_outline("SELECT name FROM").is_none());
        assert!(is_count_item("COUNT()"));
        assert!(is_count_item("count ( ) visits"));
        assert!(!is_count_item("COUNT(name)"));
        assert!(!is_count_item("COUNT() a b"));
    }

    #[test]
    fn outlines_keep_text_that_is_not_ascii() {
        // Quoted text before FROM may hold any character; the outline keeps
        // it as written, and a comma inside it does not split the item.
        let outline = query_outline("SELECT name, 'é, ü' FROM p.x:visit").expect("outline");
        assert_eq!(outline.select, ["name", "'é, ü'"]);
        assert_eq!(outline.from, "p.x:visit");
        let outline = query_outline("SELECT 'Olá — 日本' FROM p.x:visit").expect("outline");
        assert_eq!(outline.select, ["'Olá — 日本'"]);
    }
}
