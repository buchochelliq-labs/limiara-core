//! A member's own widgets on an app's Today (ADR 0048 §3, §4, §5, slice 1):
//! a Count, List or Next widget made with the builder, which only they see.
//!
//! - **A widget is a query and a way to show it.** It keeps the record
//!   query (ADR 0019) the builder wrote, as a plugin's card does, and no
//!   results. It is answered by the same code as a plugin's `count`,
//!   `list` and `next` cards (`crate::dashboard_cards`), as the member.
//! - **It grants nothing.** A widget is kept only when its query plans for
//!   the member who makes it, and planned again as the member every time
//!   it is shown: sharing and field-level security apply, and a widget
//!   whose object or fields the member can no longer read shows that it is
//!   unavailable, never rows or a number (ADR 0048 §2).
//! - **It is the member's own.** The owner is always the verified caller,
//!   never the request: no one lists, answers, changes or deletes another
//!   member's widget, and one that is not theirs is missing.
//! - **Every change is audited** and leaves an event naming the app and
//!   the widget's id and presentation, never its name, query or answer.
//!
//! Its card id is `@widget:{id}`; `@` never starts a plugin id.

use crate::app_cards::app_plugin;
use crate::dashboard_cards::{CardAnswer, ResolvedCard};
use crate::events::Change;
use crate::query::parse;
use crate::service::{MutationContext, ObjectService};
use crate::{ObjectError, ObjectTx, ValidationIssue};
use chrono::{DateTime, Utc};
use plugin_contract::cards::{MAX_CARD_FIELDS, MAX_COMPARE_LABEL};
use plugin_contract::{CardCompareDecl, CardPresentation, DashboardCardDecl, Manifest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// What starts the card id of a member's own widget.
pub const PERSONAL_WIDGET_PREFIX: &str = "@widget:";

/// The most widgets a member makes on one app's Today (ADR 0048 §5: 30
/// widgets a dashboard).
pub const MAX_PERSONAL_WIDGETS: usize = 30;

/// The longest widget name, as a card's label.
pub const MAX_WIDGET_LABEL: usize = 80;

/// The longest query a widget keeps.
pub const MAX_WIDGET_QUERY: usize = 4000;

/// The widget is not of the documented shape.
pub const PERSONAL_WIDGET_INVALID: &str = "dashboards.widget_invalid";

/// The widget's query does not plan for the member: an object or field
/// they cannot read, or a query its presentation cannot show.
pub const PERSONAL_WIDGET_UNUSABLE: &str = "dashboards.widget_unusable";

/// How a member's widget shows its answer (ADR 0048 §3): today's card
/// presentations, without a saved report's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    Count,
    List,
    Next,
}

impl WidgetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Count => "count",
            Self::List => "list",
            Self::Next => "next",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "count" => Some(Self::Count),
            "list" => Some(Self::List),
            "next" => Some(Self::Next),
            _ => None,
        }
    }

    fn presentation(self) -> CardPresentation {
        match self {
            Self::Count => CardPresentation::Count,
            Self::List => CardPresentation::List,
            Self::Next => CardPresentation::Next,
        }
    }
}

/// A count widget's comparison: a second count over the same object and
/// a few words saying what it is ("yesterday").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetCompare {
    pub query: String,
    pub label: String,
}

/// A member's own widget on an app's Today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PersonalWidget {
    pub id: Uuid,
    /// `<plugin>:<name>` of the app.
    pub app_id: String,
    pub kind: WidgetKind,
    pub label: String,
    /// The record query the builder wrote (ADR 0019).
    pub query: String,
    /// For `list` and `next`: up to three fields the query selects, shown
    /// beside each record's name.
    pub fields: Vec<String>,
    /// For `count`: an optional comparison.
    pub compare: Option<WidgetCompare>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl PersonalWidget {
    /// The widget's card id, as the shell asks for it.
    pub fn card_id(&self) -> String {
        format!("{PERSONAL_WIDGET_PREFIX}{}", self.id)
    }

    /// The widget as a card declaration, answered by the cards' code.
    fn decl(&self) -> DashboardCardDecl {
        DashboardCardDecl {
            name: self.id.simple().to_string(),
            label: self.label.clone(),
            description: None,
            presentation: self.kind.presentation(),
            query: Some(self.query.clone()),
            fields: self.fields.clone(),
            report: None,
            target: None,
            compare: self.compare.as_ref().map(|compare| CardCompareDecl {
                query: compare.query.clone(),
                label: compare.label.clone(),
            }),
            checklist: None,
            actions: Vec::new(),
            through: None,
            map: None,
            prefer: std::collections::BTreeMap::new(),
            address_fallback: None,
            call: Vec::new(),
        }
    }
}

/// The body of `POST .../apps/{app_id}/widgets` and `PUT .../widgets/{id}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutPersonalWidget {
    pub kind: WidgetKind,
    pub label: String,
    pub query: String,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub compare: Option<WidgetCompare>,
}

fn invalid(field: &str, detail: &str) -> ObjectError {
    ObjectError::Validation(vec![ValidationIssue::new(
        field,
        PERSONAL_WIDGET_INVALID,
        detail,
    )])
}

fn label_valid(label: &str, max: usize) -> bool {
    let label = label.trim();
    !label.is_empty() && label.chars().count() <= max && !label.chars().any(char::is_control)
}

impl PutPersonalWidget {
    /// Checks the documented shape: a name of 1 to 80 characters, a query
    /// of at most 4,000 that parses, at most three fields and only for a
    /// list or next widget, and a comparison, labelled in 1 to 40
    /// characters, only for a count.
    pub fn validate(&self) -> Result<(), ObjectError> {
        if !label_valid(&self.label, MAX_WIDGET_LABEL) {
            return Err(invalid("label", "A widget's name is 1 to 80 characters."));
        }
        if self.query.chars().count() > MAX_WIDGET_QUERY || parse::parse(&self.query).is_err() {
            return Err(invalid("query", "A widget needs a record query."));
        }
        if self.fields.len() > MAX_CARD_FIELDS {
            return Err(invalid("fields", "A widget shows at most three fields."));
        }
        if self.kind == WidgetKind::Count && !self.fields.is_empty() {
            return Err(invalid("fields", "A count widget shows no fields."));
        }
        let mut seen = std::collections::BTreeSet::new();
        if self.fields.iter().any(|field| !seen.insert(field.as_str())) {
            return Err(invalid("fields", "A field is shown once."));
        }
        match (&self.compare, self.kind) {
            (None, _) => {}
            (Some(compare), WidgetKind::Count) => {
                if !label_valid(&compare.label, MAX_COMPARE_LABEL) {
                    return Err(invalid(
                        "compare.label",
                        "A comparison's label is 1 to 40 characters.",
                    ));
                }
                if compare.query.chars().count() > MAX_WIDGET_QUERY
                    || parse::parse(&compare.query).is_err()
                {
                    return Err(invalid(
                        "compare.query",
                        "A comparison needs a count query.",
                    ));
                }
            }
            (Some(_), _) => {
                return Err(invalid("compare", "Only a count widget compares."));
            }
        }
        Ok(())
    }
}

/// What a widget may read before the member's own access is checked: any
/// object in service. The member's access, sharing and field-level
/// security decide the rest.
fn any_object(definition: &crate::ObjectDefinition, _object: &str) -> bool {
    definition.is_active()
}

impl ObjectService {
    /// A member makes widgets only on an app of a plugin the workspace has,
    /// as a person: a plugin installer or the record importer makes none.
    fn may_make_widgets(&self, plugins: &[&Manifest], app_id: &str) -> Result<(), ObjectError> {
        if self.caller().installer().is_some() || self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        if app_plugin(plugins, app_id).is_none() {
            return Err(ObjectError::NotFound);
        }
        Ok(())
    }

    /// Whether `widget` plans for the member, as it would be shown.
    async fn widget_plans(
        &self,
        tx: &mut dyn ObjectTx,
        widget: &PersonalWidget,
    ) -> Result<bool, ObjectError> {
        let context = self.card_context(tx, false).await?;
        Ok(self
            .usable_query(tx, &context, &widget.decl(), &any_object)
            .await?
            .is_some())
    }

    /// The caller's own widgets on an app's Today, oldest first.
    pub async fn personal_widgets(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
    ) -> Result<Vec<PersonalWidget>, ObjectError> {
        self.may_make_widgets(plugins, app_id)?;
        let mut tx = self.begin().await?;
        let widgets = tx
            .personal_widgets(self.caller().user_id(), Some(app_id))
            .await?;
        tx.commit().await?;
        Ok(widgets)
    }

    /// Makes a widget of the caller's on an app's Today. It is kept only
    /// when its query plans for them.
    pub async fn create_personal_widget(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
        input: PutPersonalWidget,
        context: MutationContext,
    ) -> Result<PersonalWidget, ObjectError> {
        self.may_make_widgets(plugins, app_id)?;
        input.validate()?;
        let now = Utc::now();
        let widget = PersonalWidget {
            id: Uuid::now_v7(),
            app_id: app_id.to_owned(),
            kind: input.kind,
            label: input.label.trim().to_owned(),
            query: input.query,
            fields: input.fields,
            compare: input.compare.map(|compare| WidgetCompare {
                query: compare.query,
                label: compare.label.trim().to_owned(),
            }),
            created_at: now,
            updated_at: now,
        };
        let user = self.caller().user_id();
        let mut tx = self.begin().await?;
        if !self.widget_plans(tx.as_mut(), &widget).await? {
            return Err(unusable());
        }
        // Serialises concurrent adds so the limit holds.
        tx.lock_metadata().await?;
        let count = tx.personal_widgets(user, Some(app_id)).await?.len();
        if count >= MAX_PERSONAL_WIDGETS {
            return Err(ObjectError::Conflict("dashboards.widgets_limit_reached"));
        }
        tx.insert_personal_widget(user, &widget).await?;
        self.record_change(tx.as_mut(), context, Change::PersonalWidgetCreated(&widget))
            .await?;
        tx.commit().await?;
        Ok(widget)
    }

    /// Changes one of the caller's widgets, whole. One that is not theirs,
    /// or not on this app, is missing.
    pub async fn update_personal_widget(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
        id: Uuid,
        input: PutPersonalWidget,
        context: MutationContext,
    ) -> Result<PersonalWidget, ObjectError> {
        self.may_make_widgets(plugins, app_id)?;
        input.validate()?;
        let user = self.caller().user_id();
        let mut tx = self.begin().await?;
        let current = tx
            .personal_widget(user, id)
            .await?
            .filter(|widget| widget.app_id == app_id)
            .ok_or(ObjectError::NotFound)?;
        let widget = PersonalWidget {
            kind: input.kind,
            label: input.label.trim().to_owned(),
            query: input.query,
            fields: input.fields,
            compare: input.compare.map(|compare| WidgetCompare {
                query: compare.query,
                label: compare.label.trim().to_owned(),
            }),
            updated_at: Utc::now(),
            ..current
        };
        if !self.widget_plans(tx.as_mut(), &widget).await? {
            return Err(unusable());
        }
        if !tx.update_personal_widget(user, &widget).await? {
            return Err(ObjectError::NotFound);
        }
        self.record_change(tx.as_mut(), context, Change::PersonalWidgetUpdated(&widget))
            .await?;
        tx.commit().await?;
        Ok(widget)
    }

    /// Deletes one of the caller's widgets. One that is not theirs, or not
    /// on this app, is missing. A member may always delete their own, even
    /// one they can no longer see the answer of.
    pub async fn delete_personal_widget(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
        id: Uuid,
        context: MutationContext,
    ) -> Result<PersonalWidget, ObjectError> {
        self.may_make_widgets(plugins, app_id)?;
        let user = self.caller().user_id();
        let mut tx = self.begin().await?;
        let widget = tx
            .personal_widget(user, id)
            .await?
            .filter(|widget| widget.app_id == app_id)
            .ok_or(ObjectError::NotFound)?;
        if !tx.delete_personal_widget(user, id).await? {
            return Err(ObjectError::NotFound);
        }
        self.record_change(tx.as_mut(), context, Change::PersonalWidgetDeleted(&widget))
            .await?;
        tx.commit().await?;
        Ok(widget)
    }

    fn personal_card(
        plugin: &str,
        widget: &PersonalWidget,
        object: Option<String>,
    ) -> ResolvedCard {
        ResolvedCard {
            id: widget.card_id(),
            plugin: plugin.to_owned(),
            label: widget.label.clone(),
            description: None,
            presentation: widget.kind.as_str(),
            route: object.as_ref().map(|object| format!("/o/{object}")),
            workspace: false,
            personal: true,
            available: object.is_some(),
            report: None,
        }
    }

    /// The caller's own widgets on the app `app_id` of `plugin`, oldest
    /// first. One whose query no longer plans for them is listed as
    /// unavailable, so they can still delete it, and answers nothing.
    pub(crate) async fn resolve_personal_widgets(
        &self,
        tx: &mut dyn ObjectTx,
        context: &crate::dashboard_cards::CardContext,
        plugin: &str,
        app_id: &str,
    ) -> Result<Vec<ResolvedCard>, ObjectError> {
        let widgets = tx
            .personal_widgets(self.caller().user_id(), Some(app_id))
            .await?;
        let mut cards = Vec::with_capacity(widgets.len());
        for widget in &widgets {
            let object = match self
                .usable_query(tx, context, &widget.decl(), &any_object)
                .await?
            {
                Some(crate::dashboard_cards::Usable::Query { object, .. }) => Some(object),
                _ => None,
            };
            cards.push(Self::personal_card(plugin, widget, object));
        }
        Ok(cards)
    }

    /// Answers one of the caller's widgets: `id` names a widget of theirs
    /// on an app of one of `plugins`. Anyone else's, or one that no longer
    /// plans for them, is [`ObjectError::NotFound`].
    pub(crate) async fn answer_personal_widget(
        &self,
        plugins: &[&Manifest],
        id: &str,
    ) -> Result<CardAnswer, ObjectError> {
        let id = Uuid::parse_str(id).map_err(|_| ObjectError::NotFound)?;
        let mut tx = self.begin().await?;
        let widget = tx
            .personal_widget(self.caller().user_id(), id)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let plugin = app_plugin(plugins, &widget.app_id)
            .ok_or(ObjectError::NotFound)?
            .id
            .clone();
        let context = self.card_context(tx.as_mut(), false).await?;
        let usable = self
            .usable_query(tx.as_mut(), &context, &widget.decl(), &any_object)
            .await?
            .ok_or(ObjectError::NotFound)?;
        let object = match &usable {
            crate::dashboard_cards::Usable::Query { object, .. } => Some(object.clone()),
            crate::dashboard_cards::Usable::Report(_) => None,
        };
        let card = Self::personal_card(&plugin, &widget, object);
        self.answer_usable(tx, &context, widget.kind.presentation(), card, usable)
            .await
    }
}

fn unusable() -> ObjectError {
    ObjectError::Validation(vec![ValidationIssue::new(
        "query",
        PERSONAL_WIDGET_UNUSABLE,
        "You can't see what this widget would show.",
    )])
}
