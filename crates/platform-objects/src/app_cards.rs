//! Workspace cards: saved reports administrators add to an app's Today
//! (ADR 0041 §5).
//!
//! A plugin's app lists the cards its manifest declares. A workspace may
//! add its own saved reports (ADR 0027) after them. Adding one grants
//! nothing:
//!
//! - **Only members who manage reports** (`reports.manage`) add or remove
//!   them, as only they share reports with the whole workspace.
//! - **Only a report shared with the workspace** can be added, and a card
//!   shows only while it still is: a report made private again leaves
//!   every Today, including its owner's, until it is shared again.
//! - **Each member sees the card only when they may run the report**, as
//!   for a plugin's report card (`crate::dashboard_cards`): its query must
//!   plan for them, field-level security included, and its rows are run as
//!   them, so sharing applies.
//! - **Every change is audited** and leaves an event naming the app and
//!   the report, never the report's name or query.
//!
//! A card is answered by `GET .../dashboard-cards/@report:{report id}`;
//! `@` never starts a plugin id, so the id cannot name a plugin's card.

use crate::events::Change;
use crate::service::{MutationContext, ObjectService};
use crate::{ObjectError, ReportVisibility, ValidationIssue, REPORTS_MANAGE_PERMISSION};
use chrono::{DateTime, Utc};
use plugin_contract::Manifest;
use serde::Serialize;
use uuid::Uuid;

/// The most reports one app's Today may hold besides its plugin's cards.
pub const MAX_APP_REPORT_CARDS: usize = 10;

/// What starts the id of a workspace card.
pub const WORKSPACE_CARD_PREFIX: &str = "@report:";

/// The report must be shared with the workspace to be a card.
pub const APP_CARD_REPORT_PRIVATE: &str = "apps.card_report_private";

/// A report on an app's Today.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppReportCard {
    /// `<plugin>:<name>` of the app.
    pub app_id: String,
    pub report_id: Uuid,
    /// Its place after the app's own cards, from 0.
    pub position: i32,
    pub added_at: DateTime<Utc>,
    pub added_by: Option<Uuid>,
}

impl AppReportCard {
    /// The card's id, as the shell asks for it.
    pub fn card_id(&self) -> String {
        format!("{WORKSPACE_CARD_PREFIX}{}", self.report_id)
    }
}

/// The plugin of the app `app_id` names, when one of `plugins` declares it.
pub(crate) fn app_plugin<'a>(plugins: &[&'a Manifest], app_id: &str) -> Option<&'a Manifest> {
    let (plugin, name) = app_id.rsplit_once(':')?;
    plugins
        .iter()
        .find(|manifest| manifest.id == plugin && manifest.apps.iter().any(|app| app.name == name))
        .copied()
}

impl ObjectService {
    fn may_manage_cards(&self) -> Result<(), ObjectError> {
        if self.caller().has(REPORTS_MANAGE_PERMISSION) {
            Ok(())
        } else {
            Err(ObjectError::PermissionDenied)
        }
    }

    /// Adds a saved report to the end of an app's Today. `plugins` are the
    /// plugins the workspace has; an app none of them declares is missing.
    pub async fn add_app_card(
        &self,
        plugins: &[&Manifest],
        app_id: &str,
        report_id: Uuid,
        context: MutationContext,
    ) -> Result<AppReportCard, ObjectError> {
        self.may_manage_cards()?;
        if app_plugin(plugins, app_id).is_none() {
            return Err(ObjectError::NotFound);
        }
        let report = self.get_report(report_id).await?;
        if report.visibility != ReportVisibility::Workspace {
            return Err(ObjectError::Validation(vec![ValidationIssue::new(
                "report_id",
                APP_CARD_REPORT_PRIVATE,
                "Share the report with the workspace before adding it to an app.",
            )]));
        }
        let mut tx = self.begin().await?;
        // Serialises concurrent adds so the count and position stay true.
        tx.lock_metadata().await?;
        let on_app: Vec<_> = tx
            .app_report_cards()
            .await?
            .into_iter()
            .filter(|card| card.app_id == app_id)
            .collect();
        if on_app.iter().any(|card| card.report_id == report_id) {
            return Err(ObjectError::Conflict("apps.card_exists"));
        }
        if on_app.len() >= MAX_APP_REPORT_CARDS {
            return Err(ObjectError::Conflict("apps.cards_limit_reached"));
        }
        let position = on_app
            .iter()
            .map(|card| card.position)
            .max()
            .map_or(0, |last| last.saturating_add(1));
        let card = AppReportCard {
            app_id: app_id.to_owned(),
            report_id,
            position,
            added_at: Utc::now(),
            added_by: Some(self.caller().user_id()),
        };
        tx.insert_app_report_card(&card).await?;
        self.record_change(tx.as_mut(), context, Change::AppCardAdded(&card))
            .await?;
        tx.commit().await?;
        Ok(card)
    }

    /// Takes a report off an app's Today. One that is not there is
    /// missing. The report itself is kept.
    pub async fn remove_app_card(
        &self,
        app_id: &str,
        report_id: Uuid,
        context: MutationContext,
    ) -> Result<AppReportCard, ObjectError> {
        self.may_manage_cards()?;
        let mut tx = self.begin_source().await?;
        let card = tx
            .app_report_cards()
            .await?
            .into_iter()
            .find(|card| card.app_id == app_id && card.report_id == report_id)
            .ok_or(ObjectError::NotFound)?;
        if !tx.delete_app_report_card(app_id, report_id).await? {
            return Err(ObjectError::NotFound);
        }
        self.record_change(tx.as_mut(), context, Change::AppCardRemoved(&card))
            .await?;
        tx.commit().await?;
        Ok(card)
    }
}
