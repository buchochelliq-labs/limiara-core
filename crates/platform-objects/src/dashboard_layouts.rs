//! A member's own arrangement of an app's Today (ADR 0048 §5, §6, slice 1):
//! the order of its widgets, the size of each and the ones they hid.
//!
//! - **Each member arranges their own view.** The arrangement is the
//!   caller's, always taken from the verified caller and never from the
//!   request, so no one reads or changes another member's.
//! - **It grants nothing.** It names widget ids, which the shell matches
//!   against the widgets the app offers the member now: an id kept for a
//!   widget that is no longer offered is ignored, and an arrangement never
//!   adds one. Each widget still runs as the member (ADR 0048 §2).
//! - **It is kept in the workspace**, per member and app, so it follows the
//!   member to their other devices and into a local workspace's file and
//!   backups, instead of the browser's storage.
//! - **Every change is audited** and leaves an event naming the app and
//!   how many widgets were placed and hidden, never the widgets' contents.
//!
//! Nothing here is a business object: an app, a widget id and a size are
//! platform metadata, as the cards of ADR 0041 §5 are.

use crate::events::Change;
use crate::service::{MutationContext, ObjectService};
use crate::{ObjectError, ValidationIssue};
use chrono::{DateTime, Utc};
use plugin_contract::Manifest;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The most widgets one arrangement names (ADR 0048 §5: 30 widgets a
/// dashboard), placed and hidden counted apart.
pub const MAX_LAYOUT_WIDGETS: usize = 30;

/// The longest widget id an arrangement keeps, as the shell's card ids.
pub const MAX_LAYOUT_WIDGET_ID: usize = 200;

/// The arrangement is not of the documented shape.
pub const DASHBOARD_LAYOUT_INVALID: &str = "dashboards.layout_invalid";

/// How much room a widget takes (ADR 0048 §6): one column, two columns,
/// or two columns at double height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetSize {
    Small,
    Medium,
    Large,
}

impl WidgetSize {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "small" => Some(Self::Small),
            "medium" => Some(Self::Medium),
            "large" => Some(Self::Large),
            _ => None,
        }
    }
}

/// One placed widget: its id and its size.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutWidget {
    pub id: String,
    pub size: WidgetSize,
}

/// A member's arrangement of one app's Today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DashboardLayout {
    /// `<plugin>:<name>` of the app.
    pub app_id: String,
    /// The widgets in the member's order, each with its size.
    pub widgets: Vec<LayoutWidget>,
    /// The widgets the member hid.
    pub hidden: Vec<String>,
    pub updated_at: DateTime<Utc>,
}

/// The body of `PUT .../apps/{app_id}/layout`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutDashboardLayout {
    pub widgets: Vec<LayoutWidget>,
    #[serde(default)]
    pub hidden: Vec<String>,
}

fn invalid(field: &str, detail: &str) -> ObjectError {
    ObjectError::Validation(vec![ValidationIssue::new(
        field,
        DASHBOARD_LAYOUT_INVALID,
        detail,
    )])
}

fn widget_id_valid(id: &str) -> bool {
    !id.is_empty()
        && id.chars().count() <= MAX_LAYOUT_WIDGET_ID
        && !id.chars().any(char::is_control)
}

impl PutDashboardLayout {
    /// Checks the documented limits: at most [`MAX_LAYOUT_WIDGETS`] placed
    /// and as many hidden, each id at most [`MAX_LAYOUT_WIDGET_ID`]
    /// characters without control characters, and none placed twice.
    pub fn validate(&self) -> Result<(), ObjectError> {
        if self.widgets.len() > MAX_LAYOUT_WIDGETS {
            return Err(invalid(
                "widgets",
                "An arrangement places at most 30 widgets.",
            ));
        }
        if self.hidden.len() > MAX_LAYOUT_WIDGETS {
            return Err(invalid(
                "hidden",
                "An arrangement hides at most 30 widgets.",
            ));
        }
        let mut placed = BTreeSet::new();
        for widget in &self.widgets {
            if !widget_id_valid(&widget.id) {
                return Err(invalid("widgets", "A widget id is 1 to 200 characters."));
            }
            if !placed.insert(widget.id.as_str()) {
                return Err(invalid("widgets", "A widget is placed once."));
            }
        }
        let mut hidden = BTreeSet::new();
        for id in &self.hidden {
            if !widget_id_valid(id) {
                return Err(invalid("hidden", "A widget id is 1 to 200 characters."));
            }
            if !hidden.insert(id.as_str()) {
                return Err(invalid("hidden", "A widget is hidden once."));
            }
        }
        Ok(())
    }
}

impl ObjectService {
    /// A member arranges only an app of a plugin the workspace has, as a
    /// person: a plugin installer or the record importer arranges nothing.
    fn may_arrange(&self, plugins: &[&Manifest], app_id: &str) -> Result<(), ObjectError> {
        if self.caller().installer().is_some() || self.caller().is_migrator() {
            return Err(ObjectError::PermissionDenied);
        }
        if crate::app_cards::app_plugin(plugins, app_id).is_none() {
            return Err(ObjectError::NotFound);
        }
        Ok(())
    }

    /// The caller's arrangement of an app's Today, or `None` when they
    /// keep the app's own. `plugins` are the plugins the workspace has; an
    /// app none of them declares is missing.
    pub async fn dashboard_layout(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
    ) -> Result<Option<DashboardLayout>, ObjectError> {
        self.may_arrange(plugins, app_id)?;
        let mut tx = self.begin().await?;
        let layout = tx.dashboard_layout(self.caller().user_id(), app_id).await?;
        tx.commit().await?;
        Ok(layout)
    }

    /// Keeps the caller's arrangement of an app's Today, replacing the one
    /// they had.
    pub async fn put_dashboard_layout(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
        input: PutDashboardLayout,
        context: MutationContext,
    ) -> Result<DashboardLayout, ObjectError> {
        self.may_arrange(plugins, app_id)?;
        input.validate()?;
        let layout = DashboardLayout {
            app_id: app_id.to_owned(),
            widgets: input.widgets,
            hidden: input.hidden,
            updated_at: Utc::now(),
        };
        let mut tx = self.begin().await?;
        tx.put_dashboard_layout(self.caller().user_id(), &layout)
            .await?;
        self.record_change(tx.as_mut(), context, Change::DashboardLayoutSaved(&layout))
            .await?;
        tx.commit().await?;
        Ok(layout)
    }

    /// Forgets the caller's arrangement, back to the app's own (ADR 0048
    /// §5, **Reset**). Whether there was one; forgetting none changes
    /// nothing and leaves no evidence.
    pub async fn reset_dashboard_layout(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
        context: MutationContext,
    ) -> Result<bool, ObjectError> {
        self.may_arrange(plugins, app_id)?;
        let mut tx = self.begin().await?;
        if !tx
            .delete_dashboard_layout(self.caller().user_id(), app_id)
            .await?
        {
            return Ok(false);
        }
        self.record_change(tx.as_mut(), context, Change::DashboardLayoutReset(app_id))
            .await?;
        tx.commit().await?;
        Ok(true)
    }
}
