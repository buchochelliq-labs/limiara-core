//! Reminders for one member (ADR 0054 §2, §5).
//!
//! A plugin's manifest may declare reminders (`[[reminders]]`, see
//! `plugin_contract::reminders`): before which records a device may remind
//! its member. A declaration grants nothing. This module answers, as the
//! member who asks, their own records whose time is ahead, each with that
//! time:
//!
//! - **Only the member's own records, through the query path.** Records
//!   the member owns whose `when` picklist holds one of the declared
//!   values, read as every query is, so sharing and field-level security
//!   apply. A declaration whose object or fields the member cannot read is
//!   left out, exactly as one that does not exist.
//! - **Only with a time the member may read**, after `now` and no later
//!   than [`WINDOW_DAYS`] ahead, soonest first.
//!
//! Nothing is written, and nothing but a record's object and that time is
//! answered: no id, no name and no other field.

use crate::model::{FieldType, ObjectDefinition};
use crate::progress_activities::{instant, literal, not_for_member};
use crate::query::QueryRequest;
use crate::service::ObjectService;
use crate::ObjectError;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use plugin_contract::{Manifest, ReminderDecl};

/// How far ahead a record's time may be, in days.
pub const WINDOW_DAYS: i64 = 7;
/// The most records one declaration answers, the soonest: far more than a
/// device writes notices for, and a bound on what one answer reads.
pub const MAX_REMINDER_RECORDS: u16 = 200;

/// A declaration the member can be offered: its object is in service and
/// they may read it and the two fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderOffer {
    /// The declaration: `<plugin>:<name>`.
    pub reminder: String,
    /// The object, by API name.
    pub object: String,
}

/// One of the member's own records whose time is ahead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReminderCandidate {
    /// The declaration that names it: `<plugin>:<name>`.
    pub reminder: String,
    /// The record's object, by API name.
    pub object: String,
    /// The time the member is reminded before.
    pub before: DateTime<Utc>,
}

/// What a device may remind its member of.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReminderAnswer {
    /// The declarations the member can be offered, whether or not any
    /// record is ahead.
    pub offers: Vec<ReminderOffer>,
    /// The records, soonest first.
    pub candidates: Vec<ReminderCandidate>,
}

impl ObjectService {
    /// The member's own records ahead of `now`, across the reminders
    /// `plugins` declare, as the member reads them now.
    pub async fn reminder_candidates(
        &self,
        plugins: &[&Manifest],
        now: DateTime<Utc>,
    ) -> Result<ReminderAnswer, ObjectError> {
        let mut answer = ReminderAnswer::default();
        for manifest in plugins {
            for decl in &manifest.reminders {
                match self.reminder(manifest, decl, now).await {
                    Ok(Some((offer, candidates))) => {
                        answer.offers.push(offer);
                        answer.candidates.extend(candidates);
                    }
                    Ok(None) => {}
                    Err(error) if not_for_member(&error) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        answer
            .candidates
            .sort_by(|a, b| (a.before, &a.reminder).cmp(&(b.before, &b.reminder)));
        Ok(answer)
    }

    /// One declaration's records; `None` when it is not for this member.
    async fn reminder(
        &self,
        manifest: &Manifest,
        decl: &ReminderDecl,
        now: DateTime<Utc>,
    ) -> Result<Option<(ReminderOffer, Vec<ReminderCandidate>)>, ObjectError> {
        let name = |short: &str| format!("{}:{short}", manifest.id);
        let (object, hidden): (ObjectDefinition, _) = {
            let mut tx = self.begin().await?;
            let access = self.access(tx.as_mut()).await?;
            let Some(object) = tx
                .object_by_api_name(&name(&decl.object))
                .await?
                .filter(|object| object.is_active() && access.for_object(object.id).read)
            else {
                return Ok(None);
            };
            let hidden = self.hidden_fields(tx.as_mut(), &access, &object).await?;
            tx.commit().await?;
            (object, hidden)
        };
        let readable = |key: &str, field_type: FieldType| {
            object.field(key).is_some_and(|field| {
                field.is_active() && field.field_type == field_type && !hidden.contains(key)
            })
        };
        let (when, before) = (name(&decl.when.field), name(&decl.before));
        if !readable(&when, FieldType::Picklist) || !readable(&before, FieldType::DateTime) {
            return Ok(None);
        }
        let Some(values) = decl
            .when
            .values
            .iter()
            .map(|value| literal(value))
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(None);
        };
        let time = |at: DateTime<Utc>| at.to_rfc3339_opts(SecondsFormat::Micros, true);
        // The member's own records ahead, as every query reads them:
        // sharing applies, and a hidden field fails planning.
        let rows = self
            .query(QueryRequest {
                q: format!(
                    "SELECT {before} FROM {object} WHERE owner = $me AND {when} IN ({values}) AND {before} > {from} AND {before} <= {to} ORDER BY {before}",
                    object = object.api_name,
                    values = values.join(", "),
                    from = time(now),
                    to = time(now + Duration::days(WINDOW_DAYS)),
                ),
                page_size: Some(MAX_REMINDER_RECORDS),
                ..QueryRequest::default()
            })
            .await?
            .rows;
        let reminder = name(&decl.name);
        let candidates = rows
            .iter()
            .filter_map(|row| {
                Some(ReminderCandidate {
                    reminder: reminder.clone(),
                    object: object.api_name.clone(),
                    before: instant(row.get(&before))?,
                })
            })
            .collect();
        Ok(Some((
            ReminderOffer {
                reminder,
                object: object.api_name.clone(),
            },
            candidates,
        )))
    }
}

/// The declaration `id` (`<plugin>:<name>`) among `plugins`: the only
/// source of its words. Nothing a workspace stores is read for them.
pub fn reminder_decl<'a>(plugins: &[&'a Manifest], id: &str) -> Option<&'a ReminderDecl> {
    let (plugin, name) = id.rsplit_once(':')?;
    plugins
        .iter()
        .find(|manifest| manifest.id == plugin)?
        .reminders
        .iter()
        .find(|decl| decl.name == name)
}
