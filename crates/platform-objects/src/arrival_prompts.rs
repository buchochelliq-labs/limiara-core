//! Arrival prompts for one member (ADR 0041 §13).
//!
//! A plugin's manifest may declare arrival prompts (`[[arrival_prompts]]`,
//! see `plugin_contract::arrival`): which records a device may ask about
//! when its member arrives at their address. A prompt grants nothing. This
//! module answers, as the member who asks, the records a device would ask
//! about today, each with where:
//!
//! - **Only the member's own records, through the query path.** Records
//!   the member owns that start today, read as every query is, so sharing
//!   and field-level security apply. A prompt whose object or fields the
//!   member cannot read is left out, exactly as one that does not exist.
//! - **Only where the action would run.** The prompt's action must be the
//!   declaring plugin's own update action, offered on the record now, one
//!   the member may complete, on a record they may edit. A record that is
//!   done, cancelled or no longer theirs is therefore never asked about.
//! - **Only coordinates the member may read.** The first of the prompt's
//!   address fields that is readable and holds coordinates; a hidden field
//!   is skipped, and so is a record a lookup points at that the member
//!   cannot open.
//!
//! Nothing is written, and nothing here knows where the device is.

use crate::model::{FieldType, ObjectDefinition};
use crate::query::QueryRequest;
use crate::service::ObjectService;
use crate::{ObjectError, QuickActionKind, Record};
use chrono::{DateTime, Utc};
use plugin_contract::{ArrivalPromptDecl, Manifest};
use serde_json::Value;
use std::collections::BTreeSet;

/// The most records one prompt answers: far more than a member's day
/// holds, and a bound on what one answer reads.
pub const MAX_ARRIVAL_RECORDS: u16 = 100;

/// A record a device may ask about on arriving, as its member reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrivalCandidate {
    /// The prompt that names it: `<plugin>:<name>`.
    pub prompt: String,
    /// The record's object, by API name.
    pub object: String,
    /// The record's public id.
    pub record: String,
    /// The record's name, for the question the unlocked app asks.
    pub name: String,
    /// The version the action expects.
    pub version: i64,
    /// The quick action accepting runs, by name.
    pub action: String,
    pub starts: DateTime<Utc>,
    pub ends: Option<DateTime<Utc>>,
    pub latitude: f64,
    pub longitude: f64,
}

/// What a device may ask its member about today.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ArrivalAnswer {
    /// The prompts the member can be asked, by id, whether or not any
    /// record is due: their object is in service and readable.
    pub prompts: Vec<String>,
    /// The records, in order of start.
    pub candidates: Vec<ArrivalCandidate>,
}

/// Errors that mean the prompt is not for this member, rather than a fault.
fn not_for_member(error: &ObjectError) -> bool {
    matches!(
        error,
        ObjectError::Validation(_) | ObjectError::NotFound | ObjectError::PermissionDenied
    )
}

/// The coordinates an address value holds, when both are numbers in range.
fn coordinates(value: Option<&Value>) -> Option<(f64, f64)> {
    let address = value?.as_object()?;
    let latitude = address.get(crate::address::LATITUDE)?.as_f64()?;
    let longitude = address.get(crate::address::LONGITUDE)?.as_f64()?;
    (latitude.is_finite()
        && longitude.is_finite()
        && (-90.0..=90.0).contains(&latitude)
        && (-180.0..=180.0).contains(&longitude))
    .then_some((latitude, longitude))
}

fn instant(value: Option<&Value>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value?.as_str()?)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}

/// What one prompt needs of its object, read once.
struct Plan {
    id: String,
    plugin: String,
    object: ObjectDefinition,
    hidden: BTreeSet<String>,
    starts: String,
    ends: Option<String>,
    action: String,
}

impl ObjectService {
    /// The records the member may be asked about on arriving, across the
    /// arrival prompts `plugins` declare, as the member reads them now.
    pub async fn arrival_candidates(
        &self,
        plugins: &[&Manifest],
    ) -> Result<ArrivalAnswer, ObjectError> {
        let mut answer = ArrivalAnswer::default();
        for manifest in plugins {
            for decl in &manifest.arrival_prompts {
                match self.arrival_prompt(manifest, decl).await {
                    Ok(Some(candidates)) => {
                        answer
                            .prompts
                            .push(format!("{}:{}", manifest.id, decl.name));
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
            .sort_by(|a, b| (a.starts, &a.record).cmp(&(b.starts, &b.record)));
        Ok(answer)
    }

    /// One prompt's records; `None` when the prompt is not for this member.
    async fn arrival_prompt(
        &self,
        manifest: &Manifest,
        decl: &ArrivalPromptDecl,
    ) -> Result<Option<Vec<ArrivalCandidate>>, ObjectError> {
        let name = |short: &str| format!("{}:{short}", manifest.id);
        let plan = {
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
            Plan {
                id: name(&decl.name),
                plugin: manifest.id.clone(),
                object,
                hidden,
                starts: name(&decl.starts),
                ends: decl.ends.as_deref().map(name),
                action: decl.action.clone(),
            }
        };
        let date_time = |key: &str| {
            plan.object.field(key).is_some_and(|field| {
                field.is_active()
                    && field.field_type == FieldType::DateTime
                    && !plan.hidden.contains(key)
            })
        };
        if !date_time(&plan.starts) || plan.ends.as_deref().is_some_and(|ends| !date_time(ends)) {
            return Ok(None);
        }
        let ends = plan
            .ends
            .as_deref()
            .map(|ends| format!(", {ends}"))
            .unwrap_or_default();
        // The member's own records that start today, as every query reads
        // them: sharing applies, and a hidden field fails planning.
        let rows = self
            .query(QueryRequest {
                q: format!(
                    "SELECT name, {starts}{ends} FROM {object} WHERE owner = $me AND {starts} = TODAY ORDER BY {starts}",
                    starts = plan.starts,
                    object = plan.object.api_name,
                ),
                page_size: Some(MAX_ARRIVAL_RECORDS),
                ..QueryRequest::default()
            })
            .await?
            .rows;
        let mut candidates = Vec::new();
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(starts) = instant(row.get(&plan.starts)) else {
                continue;
            };
            let ends = plan.ends.as_ref().and_then(|ends| instant(row.get(ends)));
            if let Some(candidate) = self
                .arrival_candidate(&plan, decl, id, starts, ends)
                .await?
            {
                candidates.push(candidate);
            }
        }
        Ok(Some(candidates))
    }

    /// The record `id` as a candidate, when its action would run for the
    /// member now and it has coordinates they may read.
    async fn arrival_candidate(
        &self,
        plan: &Plan,
        decl: &ArrivalPromptDecl,
        id: &str,
        starts: DateTime<Utc>,
        ends: Option<DateTime<Utc>>,
    ) -> Result<Option<ArrivalCandidate>, ObjectError> {
        let (record, rights) = match self
            .get_record_with_rights(&plan.object.api_name, id, false)
            .await
        {
            Ok(found) => found,
            Err(error) if not_for_member(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        if !rights.edit || !self.arrival_action_runs(plan, &record).await? {
            return Ok(None);
        }
        let mut place = None;
        for path in &decl.address {
            place = self.arrival_coordinates(plan, &record, path).await?;
            if place.is_some() {
                break;
            }
        }
        let Some((latitude, longitude)) = place else {
            return Ok(None);
        };
        Ok(Some(ArrivalCandidate {
            prompt: plan.id.clone(),
            object: plan.object.api_name.clone(),
            record: record.public_id,
            name: record.name,
            version: record.version,
            action: plan.action.clone(),
            starts,
            ends,
            latitude,
            longitude,
        }))
    }

    /// Whether the prompt's action is the plugin's own, offered on
    /// `record` now, asks nothing more, and is one the member may complete.
    async fn arrival_action_runs(&self, plan: &Plan, record: &Record) -> Result<bool, ObjectError> {
        let mut tx = self.begin().await?;
        let access = self.access(tx.as_mut()).await?;
        let declared = tx.quick_actions(plan.object.id).await?;
        tx.commit().await?;
        Ok(declared.iter().any(|action| {
            action.name == plan.action
                && action.kind == QuickActionKind::Update
                && action.owner_plugin.as_deref() == Some(plan.plugin.as_str())
                && action.fields.is_empty()
                && !action.confirm
                && crate::quick_actions::offered_on(action, record)
                && crate::quick_actions::completable(&access, &plan.object, action)
        }))
    }

    /// The coordinates `path` holds for `record`, as the member reads
    /// them: a field of the record, or of the record its lookup points at.
    async fn arrival_coordinates(
        &self,
        plan: &Plan,
        record: &Record,
        path: &str,
    ) -> Result<Option<(f64, f64)>, ObjectError> {
        let own = |short: &str| format!("{}:{short}", plan.plugin);
        let readable_address = |object: &ObjectDefinition, hidden: &BTreeSet<String>, key: &str| {
            object.field(key).is_some_and(|field| {
                field.is_active() && field.field_type == FieldType::Address && !hidden.contains(key)
            })
        };
        let Some((lookup, field)) = path.split_once('.') else {
            let key = own(path);
            if !readable_address(&plan.object, &plan.hidden, &key) {
                return Ok(None);
            }
            return Ok(coordinates(record.values.get(&key)));
        };
        let lookup = own(lookup);
        if plan.hidden.contains(&lookup) {
            return Ok(None);
        }
        let Some(reference) = plan
            .object
            .field(&lookup)
            .filter(|field| field.is_active() && field.field_type == FieldType::Lookup)
            .and_then(|field| field.reference_object_id)
        else {
            return Ok(None);
        };
        let Some(target_id) = record.values.get(&lookup).and_then(Value::as_str) else {
            return Ok(None);
        };
        let (target, hidden) = {
            let mut tx = self.begin().await?;
            let access = self.access(tx.as_mut()).await?;
            let Some(target) = tx
                .object_by_id(reference)
                .await?
                .filter(|target| target.is_active() && access.for_object(target.id).read)
            else {
                return Ok(None);
            };
            let hidden = self.hidden_fields(tx.as_mut(), &access, &target).await?;
            tx.commit().await?;
            (target, hidden)
        };
        let key = own(field);
        if !readable_address(&target, &hidden, &key) {
            return Ok(None);
        }
        match self.get_record(&target.api_name, target_id, false).await {
            Ok(found) => Ok(coordinates(found.values.get(&key))),
            Err(error) if not_for_member(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// A prompt's texts in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrivalTexts {
    /// What a locked phone asks. It names no record.
    pub question: String,
    /// What is asked when several records are due at one place.
    pub question_here: String,
    pub accept: String,
    pub decline: String,
}

/// The texts of the prompt `id` (`<plugin>:<name>`) among `plugins`, in
/// `language`, falling back to its base language and then English.
pub fn arrival_texts(plugins: &[&Manifest], id: &str, language: &str) -> Option<ArrivalTexts> {
    let (plugin, name) = id.rsplit_once(':')?;
    let decl = plugins
        .iter()
        .find(|manifest| manifest.id == plugin)?
        .arrival_prompts
        .iter()
        .find(|decl| decl.name == name)?;
    let text = |texts| ArrivalPromptDecl::text(texts, language).to_owned();
    Some(ArrivalTexts {
        question: text(&decl.question),
        question_here: text(&decl.question_here),
        accept: text(&decl.accept),
        decline: text(&decl.decline),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn coordinates_are_both_numbers_in_range() {
        assert_eq!(
            coordinates(Some(&json!({"latitude": 38.7, "longitude": -9.14}))),
            Some((38.7, -9.14))
        );
        for bad in [
            json!(null),
            json!("38.7,-9.14"),
            json!({"line1": "Rua das Flores 12"}),
            json!({"latitude": 38.7}),
            json!({"latitude": "38.7", "longitude": "-9.14"}),
            json!({"latitude": 91.0, "longitude": 0.0}),
            json!({"latitude": 0.0, "longitude": 181.0}),
        ] {
            assert_eq!(coordinates(Some(&bad)), None, "{bad}");
        }
        assert_eq!(coordinates(None), None);
    }
}
