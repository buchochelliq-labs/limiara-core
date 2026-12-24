//! Activities in progress for one member (ADR 0054 §2, §4).
//!
//! A plugin's manifest may declare activities in progress
//! (`[[progress_activities]]`, see `plugin_contract::progress`): which
//! records a device may show as in progress on its lock screen. A
//! declaration grants nothing. This module answers, as the member who
//! asks, their own records that are in progress now, each with the time it
//! has been in progress since:
//!
//! - **Only the member's own records, through the query path.** Records
//!   the member owns whose `when` picklist holds one of the declared
//!   values, read as every query is, so sharing and field-level security
//!   apply. A declaration whose object or fields the member cannot read is
//!   left out, exactly as one that does not exist.
//! - **Only with a time the member may read.** A record whose `since`
//!   field is empty, or is not a time, is left out.
//!
//! Nothing is written, and nothing but a record's id and that time is
//! answered: no name and no other field is read.

use crate::model::{FieldType, ObjectDefinition};
use crate::query::QueryRequest;
use crate::service::ObjectService;
use crate::ObjectError;
use chrono::{DateTime, Utc};
use plugin_contract::{Manifest, ProgressActivityDecl};
use serde_json::Value;

/// The most records one declaration answers: far more than a member has
/// in progress at once, and a bound on what one answer reads.
pub const MAX_PROGRESS_RECORDS: u16 = 50;

/// A declaration the member can be shown: its object is in service and
/// they may read it and the two fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressOffer {
    /// The declaration: `<plugin>:<name>`.
    pub activity: String,
    /// The object, by API name.
    pub object: String,
    /// The picklist that says a record is in progress, by API name.
    pub when_field: String,
    /// The values it holds while the record is in progress.
    pub when_values: Vec<String>,
    /// The date-and-time field it has been in progress since, by API name.
    pub since_field: String,
}

/// One of the member's own records that is in progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressCandidate {
    /// The declaration that names it: `<plugin>:<name>`.
    pub activity: String,
    /// The record's object, by API name.
    pub object: String,
    /// The record's public id.
    pub record: String,
    pub since: DateTime<Utc>,
}

/// What a device may show its member as in progress.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProgressAnswer {
    /// The declarations the member can be shown, whether or not any record
    /// is in progress.
    pub offers: Vec<ProgressOffer>,
    /// The records in progress, the earliest started first.
    pub candidates: Vec<ProgressCandidate>,
}

/// Errors that mean the declaration is not for this member, rather than a
/// fault.
pub(crate) fn not_for_member(error: &ObjectError) -> bool {
    matches!(
        error,
        ObjectError::Validation(_) | ObjectError::NotFound | ObjectError::PermissionDenied
    )
}

pub(crate) fn instant(value: Option<&Value>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value?.as_str()?)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// A value as a query literal, when it is one a picklist can hold.
pub(crate) fn literal(value: &str) -> Option<String> {
    (!value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')))
    .then(|| format!("'{value}'"))
}

impl ObjectService {
    /// The member's own records in progress, across the activities in
    /// progress `plugins` declare, as the member reads them now.
    pub async fn progress_candidates(
        &self,
        plugins: &[&Manifest],
    ) -> Result<ProgressAnswer, ObjectError> {
        let mut answer = ProgressAnswer::default();
        for manifest in plugins {
            for decl in &manifest.progress_activities {
                match self.progress_activity(manifest, decl).await {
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
            .sort_by(|a, b| (a.since, &a.record).cmp(&(b.since, &b.record)));
        Ok(answer)
    }

    /// One declaration's records; `None` when it is not for this member.
    async fn progress_activity(
        &self,
        manifest: &Manifest,
        decl: &ProgressActivityDecl,
    ) -> Result<Option<(ProgressOffer, Vec<ProgressCandidate>)>, ObjectError> {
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
        let (when, since) = (name(&decl.when.field), name(&decl.since));
        if !readable(&when, FieldType::Picklist) || !readable(&since, FieldType::DateTime) {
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
        // The member's own records in progress, as every query reads them:
        // sharing applies, and a hidden field fails planning. Not ordered
        // by the query, which sorts only by indexed fields: the answer is
        // sorted here, and a member has far fewer in progress than a page.
        let rows = self
            .query(QueryRequest {
                q: format!(
                    "SELECT {since} FROM {object} WHERE owner = $me AND {when} IN ({values})",
                    object = object.api_name,
                    values = values.join(", "),
                ),
                page_size: Some(MAX_PROGRESS_RECORDS),
                ..QueryRequest::default()
            })
            .await?
            .rows;
        let activity = name(&decl.name);
        let candidates = rows
            .iter()
            .filter_map(|row| {
                Some(ProgressCandidate {
                    activity: activity.clone(),
                    object: object.api_name.clone(),
                    record: row.get("id")?.as_str()?.to_owned(),
                    since: instant(row.get(&since))?,
                })
            })
            .collect();
        Ok(Some((
            ProgressOffer {
                activity,
                object: object.api_name.clone(),
                when_field: when,
                when_values: decl.when.values.clone(),
                since_field: since,
            },
            candidates,
        )))
    }
}

/// A declaration's texts in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressTexts {
    /// What the lock screen shows. It names no record.
    pub label: String,
    /// What the member's switch on the device says.
    pub setting: String,
}

/// The texts of the declaration `id` (`<plugin>:<name>`) among `plugins`,
/// in `language`, falling back to its base language and then English. They
/// come from the manifest and nowhere else: nothing a workspace stores is
/// read here.
pub fn progress_texts(plugins: &[&Manifest], id: &str, language: &str) -> Option<ProgressTexts> {
    let (plugin, name) = id.rsplit_once(':')?;
    let decl = plugins
        .iter()
        .find(|manifest| manifest.id == plugin)?
        .progress_activities
        .iter()
        .find(|decl| decl.name == name)?;
    let text = |texts| plugin_contract::arrival::text_in(texts, language).to_owned();
    Some(ProgressTexts {
        label: text(&decl.label),
        setting: text(&decl.setting),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_picklist_value_becomes_a_literal() {
        assert_eq!(literal("in_progress").as_deref(), Some("'in_progress'"));
        for bad in ["", "it's", "a b", "x') OR owner != $me --"] {
            assert_eq!(literal(bad), None, "{bad}");
        }
    }
}
