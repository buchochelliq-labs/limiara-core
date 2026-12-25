//! Apps for one member (ADR 0041 §6).
//!
//! A plugin's manifest may declare apps (`[[apps]]`, see
//! `plugin_contract::apps`): named, ordered navigation with its own home.
//! An app grants nothing. [`ObjectService::resolve_apps`] turns the
//! declarations of the plugins a workspace has into what the caller may
//! see, inside the engine that decides every read:
//!
//! - **Objects and views** are shown only when the caller can read the
//!   object, which must be in service and belong to the plugin the item
//!   names. Their labels are the object's definition as it is now, so a
//!   relabelling applies.
//! - **Reports** are shown only when the caller sees the report (its own
//!   sharing, ADR 0027) and can read the object its query starts from. A
//!   report the workspace deleted, or one hidden with its plugin, is gone.
//! - **The reports page** is shown only in an app the caller can already
//!   use, and only where the host serves reports.
//! - **An app with no readable object or report is left out whole**: its
//!   name, its items and their number never reach the caller. An app that
//!   lists any of its plugin's own needs one of those: another plugin's
//!   objects alone do not offer it.
//! - **The apps come in the order they ask for** (`order`, lowest first),
//!   those that ask for none after them, then by plugin id, then as their
//!   plugin declares them, whatever order the host names the plugins in.
//!   The first is the one a member who chose none opens on.
//!
//! [`ObjectService::check_plugin_apps`] runs when a workspace enables a
//! plugin, where its dependencies' objects are known: it reports the items
//! that name a dependency's object or report the workspace does not have,
//! unless it is an optional dependency that is not there at all. Such an
//! item is never shown; enabling goes ahead.

use crate::dashboard_cards::ResolvedCard;
use crate::model::ObjectDefinition;
use crate::service::ObjectService;
use crate::ObjectError;
use plugin_contract::{AppItem, AppViewDecl, CardRef, Manifest};
use serde::Serialize;
use std::collections::BTreeMap;
use uuid::Uuid;

/// An app item names a dependency's object or report the workspace does
/// not have.
pub const PLUGIN_APP_ITEM_UNRESOLVED: &str = "apps.plugin_app_item_unresolved";

/// An app as one member sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedApp {
    /// `<plugin>:<name>`: stable across upgrades, and what a member's
    /// default names.
    pub id: String,
    pub plugin: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// A token from `plugin_contract::apps::APP_ICONS`.
    pub icon: String,
    pub items: Vec<ResolvedAppItem>,
    /// The cards of the app's Today home, in order: only those the member
    /// may use (ADR 0041 §5, `crate::dashboard_cards`).
    pub cards: Vec<ResolvedCard>,
}

/// What an item opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AppItemKind {
    Object,
    Report,
    Reports,
}

/// One item of an app, resolved for the caller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedAppItem {
    pub id: String,
    pub kind: AppItemKind,
    /// The object's plural label or the report's name, as they are now.
    pub label: String,
    pub route: String,
    /// The object an object item opens, by API name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<&'static str>,
}

/// An item [`ObjectService::check_plugin_apps`] could not resolve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginAppIssue {
    pub app: String,
    pub item: String,
    pub code: &'static str,
}

/// Whether one of `cards` shows the report `report` (not merely links to
/// it: a card's heading may link elsewhere).
fn cards_show_report(cards: &[ResolvedCard], report: Option<Uuid>) -> bool {
    report.is_some_and(|report| cards.iter().any(|card| card.report == Some(report)))
}

fn owned_by(object: &ObjectDefinition, plugin: &str) -> bool {
    object.owner_plugin.as_deref() == Some(plugin)
}

fn same_report(report: &crate::Report, plugin: &str, name: &str) -> bool {
    report.owner_plugin.as_deref() == Some(plugin) && report.plugin_report.as_deref() == Some(name)
}

impl ObjectService {
    /// The apps `plugins` declare, resolved for the caller: only items they
    /// can read, and only apps with at least one readable object or report.
    /// `reports` says whether the host serves reports; without them report
    /// items and the reports page are left out. A plugin that declares
    /// objects offers its apps only while one of them is in service.
    pub async fn resolve_apps(
        &self,
        plugins: &[&Manifest],
        reports: bool,
    ) -> Result<Vec<ResolvedApp>, ObjectError> {
        if plugins.iter().all(|manifest| manifest.apps.is_empty()) {
            return Ok(Vec::new());
        }
        let mut tx = self.begin().await?;
        let in_service = tx.list_objects().await?;
        tx.commit().await?;
        let listed = self.list_objects().await?;
        let readable: BTreeMap<&str, &ObjectDefinition> = listed
            .iter()
            .filter(|(_, access)| access.read)
            .map(|(object, _)| (object.api_name.as_str(), object))
            .collect();
        let visible_reports = if reports {
            self.list_reports().await?
        } else {
            Vec::new()
        };
        let mut declared: Vec<_> = plugins
            .iter()
            .flat_map(|manifest| manifest.apps.iter().map(move |app| (*manifest, app)))
            .collect();
        // Stable, so a plugin's own apps keep the order it declares them in.
        declared
            .sort_by_key(|(manifest, app)| (app.order.is_none(), app.order, manifest.id.as_str()));
        let mut apps = Vec::new();
        // Cards are resolved in one transaction, each once.
        let mut cards_tx = None;
        let mut card_cache = BTreeMap::new();
        for (manifest, app) in declared {
            let serving = manifest.objects.is_empty()
                || in_service
                    .iter()
                    .any(|object| owned_by(object, &manifest.id));
            if !serving {
                continue;
            }
            let mut items = Vec::new();
            // Usable with one of its plugin's own, or, when it lists none, with
            // any. Reports the host does not serve are not among them.
            let own = |item: &AppItem| item.plugin() == Some(manifest.id.as_str());
            let needs_own = app
                .items
                .iter()
                .filter_map(|item| item.resolve(&manifest.id))
                .any(|item| own(&item) && (reports || !matches!(item, AppItem::Report { .. })));
            let mut usable = false;
            for item in app
                .items
                .iter()
                .filter_map(|item| item.resolve(&manifest.id))
            {
                let counts = !needs_own || own(&item);
                match item {
                    AppItem::Object { api_name, view } => {
                        let plugin = api_name.split_once(':').map_or("", |(plugin, _)| plugin);
                        let Some(object) = readable
                            .get(api_name.as_str())
                            .filter(|object| owned_by(object, plugin))
                        else {
                            continue;
                        };
                        usable |= counts;
                        let view = view.map(AppViewDecl::as_str);
                        items.push(ResolvedAppItem {
                            id: match view {
                                Some(view) => format!("objects.{api_name}.{view}"),
                                None => format!("objects.{api_name}"),
                            },
                            kind: AppItemKind::Object,
                            label: object.plural_label.clone(),
                            route: match view {
                                Some(view) => format!("/o/{api_name}?view={view}"),
                                None => format!("/o/{api_name}"),
                            },
                            object: Some(api_name.clone()),
                            view,
                        });
                    }
                    AppItem::Report { plugin, name } => {
                        let Some(report) = visible_reports
                            .iter()
                            .find(|report| same_report(report, &plugin, &name))
                        else {
                            continue;
                        };
                        // Its rows come from the object its query starts
                        // from: a member who cannot read that sees nothing.
                        let base = crate::query::parse::parse(&report.query)
                            .ok()
                            .and_then(|query| query.from.segments.first().cloned());
                        if !base.is_some_and(|base| readable.contains_key(base.as_str())) {
                            continue;
                        }
                        usable |= counts;
                        items.push(ResolvedAppItem {
                            id: format!("reports.{plugin}:{name}"),
                            kind: AppItemKind::Report,
                            label: report.name.clone(),
                            route: format!("/reports/{}", report.id),
                            object: None,
                            view: None,
                        });
                    }
                    AppItem::ReportsPage => {
                        // The contract refuses a second reports page.
                        if reports {
                            items.push(ResolvedAppItem {
                                id: "reports".into(),
                                kind: AppItemKind::Reports,
                                label: "Reports".into(),
                                route: "/reports".into(),
                                object: None,
                                view: None,
                            });
                        }
                    }
                }
            }
            if !usable {
                continue;
            }
            let cards = if app.cards.is_empty() {
                Vec::new()
            } else {
                let tx = match &mut cards_tx {
                    Some(tx) => tx,
                    None => {
                        let mut tx = self.begin().await?;
                        let context = self.card_context(tx.as_mut(), reports).await?;
                        cards_tx.insert((tx, context))
                    }
                };
                let refs: Vec<CardRef> = app
                    .cards
                    .iter()
                    .map(|card| CardRef::resolve(card, &manifest.id))
                    .collect();
                self.resolve_cards(tx.0.as_mut(), &tx.1, plugins, &refs, &mut card_cache)
                    .await?
            };
            // Then the reports the workspace added to this app.
            let app_id = format!("{}:{}", manifest.id, app.name);
            let mut cards = cards;
            if reports {
                let tx = match &mut cards_tx {
                    Some(tx) => tx,
                    None => {
                        let mut tx = self.begin().await?;
                        let context = self.card_context(tx.as_mut(), reports).await?;
                        cards_tx.insert((tx, context))
                    }
                };
                let added = self
                    .resolve_workspace_cards(tx.0.as_mut(), &tx.1, &manifest.id, &app_id)
                    .await?;
                // A report the plugin's cards already show is not shown twice.
                let added: Vec<_> = added
                    .into_iter()
                    .filter(|card| !cards_show_report(&cards, card.report))
                    .collect();
                cards.extend(added);
            }
            // Then the member's own widgets (ADR 0048 §5).
            {
                let tx = match &mut cards_tx {
                    Some(tx) => tx,
                    None => {
                        let mut tx = self.begin().await?;
                        let context = self.card_context(tx.as_mut(), reports).await?;
                        cards_tx.insert((tx, context))
                    }
                };
                let own = self
                    .resolve_personal_widgets(tx.0.as_mut(), &tx.1, &manifest.id, &app_id)
                    .await?;
                cards.extend(own);
            }
            apps.push(ResolvedApp {
                id: app_id,
                plugin: manifest.id.clone(),
                label: self.manifest_text(
                    manifest,
                    &format!("apps.{}.label", app.name),
                    &app.label,
                ),
                description: app.description.as_ref().map(|text| {
                    self.manifest_text(manifest, &format!("apps.{}.description", app.name), text)
                }),
                icon: app.icon.clone(),
                items,
                cards,
            });
        }
        if let Some((tx, _)) = cards_tx {
            tx.commit().await?;
        }
        Ok(apps)
    }

    /// The items of `manifest`'s apps that name a dependency's object or
    /// report the caller's workspace does not have. An optional dependency
    /// with nothing in service there is expected and not reported; one in
    /// service that lacks the item is. Only a plugin installer
    /// for `manifest.id` may ask; the plugin's own objects and reports are
    /// checked by the contract when the manifest is read.
    pub async fn check_plugin_apps(
        &self,
        manifest: &Manifest,
    ) -> Result<Vec<PluginAppIssue>, ObjectError> {
        if self.caller().installer() != Some(manifest.id.as_str()) {
            return Err(ObjectError::PermissionDenied);
        }
        let mut issues = Vec::new();
        if manifest.apps.is_empty() {
            return Ok(issues);
        }
        let mut tx = self.begin().await?;
        let reports = tx.reports().await?;
        let in_service = tx.list_objects().await?;
        let absent = |plugin: &str| {
            manifest.optional_dependencies.contains_key(plugin)
                && !in_service.iter().any(|object| owned_by(object, plugin))
                && !reports
                    .iter()
                    .any(|report| report.owner_plugin.as_deref() == Some(plugin))
        };
        for app in &manifest.apps {
            for item in app
                .items
                .iter()
                .filter_map(|item| item.resolve(&manifest.id))
            {
                let Some(plugin) = item
                    .plugin()
                    .filter(|plugin| *plugin != manifest.id && !absent(plugin))
                else {
                    continue;
                };
                let (found, named) = match &item {
                    AppItem::Object { api_name, .. } => (
                        tx.object_by_api_name(api_name)
                            .await?
                            .is_some_and(|object| owned_by(&object, plugin)),
                        api_name.clone(),
                    ),
                    AppItem::Report { name, .. } => (
                        reports
                            .iter()
                            .any(|report| same_report(report, plugin, name)),
                        format!("{plugin}:{name}"),
                    ),
                    AppItem::ReportsPage => continue,
                };
                if !found {
                    issues.push(PluginAppIssue {
                        app: app.name.clone(),
                        item: named,
                        code: PLUGIN_APP_ITEM_UNRESOLVED,
                    });
                }
            }
        }
        tx.commit().await?;
        Ok(issues)
    }
}
