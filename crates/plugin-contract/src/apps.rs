//! Apps a plugin declares (ADR 0041 §6).
//!
//! `[[apps]]` in `plugin.toml` describes an app: a named, ordered set of
//! navigation items with its own home. The declaration is inert data and
//! purely presentational: an app never grants access. The kernel resolves
//! each app for the member who asks, through the object engine: an item
//! whose object or report the member cannot read is left out, and an app
//! with no readable item is not offered at all.
//!
//! An item names one of:
//!
//! - an object: `object = "lead"` for the plugin's own, or
//!   `object = "<dependency id>:<name>"` for a dependency's;
//! - a view of an object: the same, with `view = "list"`, `"board"` or
//!   `"calendar"`;
//! - a saved report: `report = "<name>"` for one the plugin declares, or
//!   `report = "<dependency id>:<name>"` for a dependency's;
//! - the reports page: `page = "reports"`.
//!
//! An app may say where it comes among the workspace's apps with `order`.
//!
//! What the contract can check, it checks here: the plugin's own objects
//! and reports, that a qualified name names a declared dependency, that a
//! view suits the plugin's own object, duplicates and limits. Whether a
//! dependency declares what an item names is checked when a workspace
//! enables the plugin, where the dependency's objects are known.

use crate::cards::{CardRef, DashboardCardDecl};
use crate::objects::{valid_object_name, ObjectDecl, ObjectFieldDecl, ObjectFieldType};
use crate::ReportDecl;
use serde::{Deserialize, Serialize};

/// Apps per plugin.
pub const MAX_PLUGIN_APPS: usize = 4;
/// Items per app.
pub const MAX_APP_ITEMS: usize = 30;
/// Characters in an app's label.
pub const MAX_APP_LABEL: usize = 80;
/// Characters in an app's description.
pub const MAX_APP_DESCRIPTION: usize = 200;
/// Cards on an app's home.
pub const MAX_APP_CARDS: usize = 8;

/// The highest `order` an app may name.
pub const MAX_APP_ORDER: u16 = 1000;

/// The icons an app may name: tokens the shell maps to its own glyphs.
/// Plugin-provided markup is never drawn.
pub const APP_ICONS: [&str; 12] = [
    "sales",
    "service",
    "visits",
    "jobs",
    "people",
    "organisations",
    "activity",
    "tasks",
    "cases",
    "calendar",
    "reports",
    "map",
];

/// An app a plugin declares.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AppDecl {
    /// Unique per plugin: `[a-z][a-z0-9_]*`. It names the app across
    /// upgrades and in a member's default; it is never shown.
    pub name: String,
    /// The app's name in the shell.
    pub label: String,
    /// One line saying what the app holds, shown in the switcher.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// One of [`APP_ICONS`].
    pub icon: String,
    /// Where the app comes among the workspace's apps, lowest first, from
    /// 1 to [`MAX_APP_ORDER`]; the first one opens on start for a member
    /// who has chosen none. An app without one comes after those with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u16>,
    /// The app's navigation, in order.
    pub items: Vec<AppItemDecl>,
    /// The cards of the app's Today home, in order (ADR 0041 §5): `name`
    /// for one of the plugin's `[[dashboard_cards]]`, or
    /// `<dependency id>:<name>` for a dependency's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<String>,
}

/// One navigation item of an app: exactly one of `object`, `report` and
/// `page`, and `view` only with `object`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AppItemDecl {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<AppViewDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<AppPageDecl>,
}

/// A view of an object an item opens.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum AppViewDecl {
    List,
    Board,
    Calendar,
}

impl AppViewDecl {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::List => "list",
            Self::Board => "board",
            Self::Calendar => "calendar",
        }
    }
}

/// A platform page an item opens.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum AppPageDecl {
    Reports,
}

/// What an item opens, with names qualified by their plugin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum AppItem {
    /// An object's API name (`<plugin>:<name>`), and the view it opens in.
    Object {
        api_name: String,
        view: Option<AppViewDecl>,
    },
    /// A plugin's declared report: the plugin and the report's name.
    Report { plugin: String, name: String },
    /// The reports page.
    ReportsPage,
}

impl AppItem {
    /// The plugin an object or report item belongs to.
    pub fn plugin(&self) -> Option<&str> {
        match self {
            Self::Object { api_name, .. } => api_name.split_once(':').map(|(plugin, _)| plugin),
            Self::Report { plugin, .. } => Some(plugin),
            Self::ReportsPage => None,
        }
    }
}

impl AppItemDecl {
    /// What the item opens, qualifying unqualified names with `plugin_id`.
    /// `None` when the item is not one of the shapes the contract allows.
    pub fn resolve(&self, plugin_id: &str) -> Option<AppItem> {
        let qualify = |name: &str| match name.split_once(':') {
            Some((plugin, name)) => (plugin.to_owned(), name.to_owned()),
            None => (plugin_id.to_owned(), name.to_owned()),
        };
        match (&self.object, &self.report, &self.page) {
            (Some(object), None, None) => {
                let (plugin, name) = qualify(object);
                Some(AppItem::Object {
                    api_name: format!("{plugin}:{name}"),
                    view: self.view,
                })
            }
            (None, Some(report), None) if self.view.is_none() => {
                let (plugin, name) = qualify(report);
                Some(AppItem::Report { plugin, name })
            }
            (None, None, Some(AppPageDecl::Reports)) if self.view.is_none() => {
                Some(AppItem::ReportsPage)
            }
            _ => None,
        }
    }
}

/// Why an app declaration was refused, naming the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDeclIssue {
    pub app: String,
    pub reason: &'static str,
}

/// What an app's items may name: the plugin's own objects and reports,
/// and its dependencies'.
pub struct AppScope<'a> {
    pub plugin_id: &'a str,
    pub objects: &'a [ObjectDecl],
    pub reports: &'a [ReportDecl],
    /// The plugin's own dashboard cards.
    pub cards: &'a [DashboardCardDecl],
    /// The plugin's dependencies and optional dependencies, by id.
    pub dependencies: Vec<&'a str>,
}

/// Checks a plugin's app declarations.
pub fn validate_apps(apps: &[AppDecl], scope: &AppScope<'_>) -> Result<(), AppDeclIssue> {
    if apps.len() > MAX_PLUGIN_APPS {
        return Err(AppDeclIssue {
            app: String::new(),
            reason: "a plugin may declare at most 4 apps",
        });
    }
    let mut names = std::collections::BTreeSet::new();
    for app in apps {
        let issue = |reason| AppDeclIssue {
            app: app.name.clone(),
            reason,
        };
        if !valid_object_name(&app.name) {
            return Err(issue(
                "an app's name must be a lowercase letter followed by lowercase letters, digits or single underscores, up to 63",
            ));
        }
        if !names.insert(app.name.as_str()) {
            return Err(issue("duplicate app name"));
        }
        let label = app.label.trim();
        if label.is_empty() || label.chars().count() > MAX_APP_LABEL {
            return Err(issue("an app's label must have 1 to 80 characters"));
        }
        if app.description.as_deref().is_some_and(|text| {
            text.trim().is_empty() || text.chars().count() > MAX_APP_DESCRIPTION
        }) {
            return Err(issue("an app's description must have 1 to 200 characters"));
        }
        if !APP_ICONS.contains(&app.icon.as_str()) {
            return Err(issue("an app's icon must be one the shell knows"));
        }
        if app
            .order
            .is_some_and(|order| order == 0 || order > MAX_APP_ORDER)
        {
            return Err(issue("an app's order must be 1 to 1000"));
        }
        if app.items.is_empty() || app.items.len() > MAX_APP_ITEMS {
            return Err(issue("an app must have 1 to 30 items"));
        }
        let mut seen = std::collections::BTreeSet::new();
        for item in &app.items {
            let Some(resolved) = item.resolve(scope.plugin_id) else {
                return Err(issue(
                    "an app item names exactly one of object, report or page, and a view only with an object",
                ));
            };
            check_item(&resolved, scope).map_err(issue)?;
            if !seen.insert(resolved) {
                return Err(issue("duplicate app item"));
            }
        }
        if app.cards.len() > MAX_APP_CARDS {
            return Err(issue("an app's home has at most 8 cards"));
        }
        let mut cards = std::collections::BTreeSet::new();
        for card in &app.cards {
            let card = CardRef::resolve(card, scope.plugin_id);
            if !valid_object_name(&card.name) {
                return Err(issue("an app's card names a card by a valid name"));
            }
            if card.plugin == scope.plugin_id {
                if !scope
                    .cards
                    .iter()
                    .any(|declared| declared.name == card.name)
                {
                    return Err(issue(
                        "an app's card names a card the plugin does not declare",
                    ));
                }
            } else if !scope.dependencies.contains(&card.plugin.as_str()) {
                return Err(issue(
                    "an app's cards may be only the plugin's own or its dependencies'",
                ));
            }
            if !cards.insert(card) {
                return Err(issue("duplicate app card"));
            }
        }
    }
    Ok(())
}

pub(crate) fn check_item(item: &AppItem, scope: &AppScope<'_>) -> Result<(), &'static str> {
    let (plugin, name) = match item {
        AppItem::ReportsPage => return Ok(()),
        AppItem::Object { api_name, .. } => api_name.split_once(':').unwrap_or(("", "")),
        AppItem::Report { plugin, name } => (plugin.as_str(), name.as_str()),
    };
    if !valid_object_name(name) {
        return Err("an app item names an object or report by a valid name");
    }
    if plugin != scope.plugin_id {
        return if scope.dependencies.contains(&plugin) {
            Ok(())
        } else {
            Err("an app item may name only the plugin's own objects and reports, or its dependencies'")
        };
    }
    match item {
        AppItem::Object { view, .. } => {
            let Some(object) = scope.objects.iter().find(|object| object.name == name) else {
                return Err("an app item names an object the plugin does not declare");
            };
            let has = |accept: fn(&ObjectFieldDecl) -> bool| object.fields.iter().any(accept);
            match view {
                Some(AppViewDecl::Board)
                    if !has(|field| field.field_type == ObjectFieldType::Picklist) =>
                {
                    Err("a board view needs an object with a picklist field")
                }
                Some(AppViewDecl::Calendar)
                    if !has(|field| {
                        matches!(
                            field.field_type,
                            ObjectFieldType::Date | ObjectFieldType::DateTime
                        ) && field.indexed
                    }) =>
                {
                    Err("a calendar view needs an object with an indexed date or date-time field")
                }
                _ => Ok(()),
            }
        }
        AppItem::Report { .. } => {
            if scope.reports.iter().any(|report| report.name == name) {
                Ok(())
            } else {
                Err("an app item names a report the plugin does not declare")
            }
        }
        AppItem::ReportsPage => Ok(()),
    }
}
